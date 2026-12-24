//
// Performance tests for the RBAC permission system
// Validates performance requirements:
// - P95 latency < 50ms
// - Support 1000+ QPS
// - Cache hit rate > 90%
//

#[cfg(test)]
mod performance_tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::RwLock;
    use std::time::Instant;

    async fn setup_test_checker() -> CachedPermissionChecker {
        let cache = Arc::new(RwLock::new(
            PermissionCache::new("redis://localhost:6379/1")
                .expect("Failed to create Redis cache")
        ));
        let db = Arc::new(
            sea_orm::Database::connect("postgres://localhost:5432/herald_test")
                .await
                .expect("Failed to connect to database")
        );
        CachedPermissionChecker::new(db, cache)
    }

    ///
    #[tokio::test]
    #[ignore] // Run with: cargo test --release -- --ignored
    async fn bench_permission_check_p95_latency() {
        let checker = setup_test_checker().await;
        let realm_id = "test-realm";
        let user_id = "test-user";
        let resource = "users";
        let action = "view";

        let mut latencies = Vec::with_capacity(1000);

        for _ in 0..1000 {
            let start = Instant::now();
            let _ = checker.check_permission(realm_id, user_id, resource, action).await;
            let latency = start.elapsed().as_millis();
            latencies.push(latency);
        }

        latencies.sort();
        let p95_index = (latencies.len() as f64 * 0.95) as usize;
        let p95 = latencies[p95_index];

        assert!(p95 < 50, "P95 latency {}ms exceeds 50ms threshold", p95);
        println!("P95 latency: {}ms", p95);
    }

    /// Target: cache hit rate > 90% over 1000 repeated checks.
    #[tokio::test]
    #[ignore] // Run with: cargo test --release -- --ignored
    async fn bench_cache_hit_rate() {
        let checker = setup_test_checker().await;
        let realm_id = "test-realm";
        let user_id = "test-user";
        let resource = "users";
        let action = "view";

        let _ = checker.check_permission(realm_id, user_id, resource, action).await;

        let mut cache_hits = 0;
        let total_checks = 1000;

        for _ in 0..total_checks {
            let start = Instant::now();
            let _ = checker.check_permission(realm_id, user_id, resource, action).await;
            let elapsed = start.elapsed();

            // Latency < 1ms is treated as a cache hit (DB access is slower).
            if elapsed.as_millis() < 1 {
                cache_hits += 1;
            }
        }

        let hit_rate = (cache_hits as f64 / total_checks as f64) * 100.0;
        assert!(
            hit_rate > 90.0,
            "Cache hit rate {:.2}% is below 90% threshold",
            hit_rate
        );
        println!("Cache hit rate: {:.2}%", hit_rate);
    }

    /// Target: 100 concurrent checks, no errors, P95 < 50ms.
    #[tokio::test]
    #[ignore] // Run with: cargo test --release -- --ignored
    async fn bench_concurrent_permission_checks() {
        let checker = Arc::new(setup_test_checker().await);
        let realm_id = "test-realm";
        let user_id = "test-user";
        let resource = "users";
        let action = "view";

        let mut handles = Vec::with_capacity(100);

        for i in 0..100 {
            let checker_clone = checker.clone();
            let realm_id = realm_id.to_string();
            let user_id = format!("{}-{}", user_id, i);
            let resource = resource.to_string();
            let action = action.to_string();

            handles.push(tokio::spawn(async move {
                let start = Instant::now();
                let result = checker_clone
                    .check_permission(&realm_id, &user_id, &resource, &action)
                    .await;
                let latency = start.elapsed().as_millis();
                (result, latency)
            }));
        }

        let mut latencies = Vec::new();
        let mut errors = 0;

        for handle in handles {
            match handle.await {
                Ok((Ok(_), latency)) => latencies.push(latency),
                Ok((Err(_), _)) => errors += 1,
                Err(_) => errors += 1,
            }
        }

        assert_eq!(errors, 0, "Concurrent checks had {} errors", errors);

        latencies.sort();
        let p95_index = (latencies.len() as f64 * 0.95) as usize;
        let p95 = latencies[p95_index];

        assert!(p95 < 50, "P95 latency {}ms exceeds 50ms threshold", p95);
        println!("Concurrent P95 latency: {}ms", p95);
    }

    /// Target: cache invalidated in < 10ms.
    #[tokio::test]
    #[ignore] // Run with: cargo test --release -- --ignored
    async fn bench_cache_invalidation() {
        let checker = setup_test_checker().await;
        let realm_id = "test-realm";
        let user_id = "test-user";

        let _ = checker
            .check_permission(realm_id, user_id, "users", "view")
            .await;

        let start = Instant::now();
        let _ = checker
            .invalidate_user_cache(realm_id, user_id)
            .await;
        let invalidation_time = start.elapsed().as_millis();

        assert!(
            invalidation_time < 10,
            "Cache invalidation took {}ms, exceeds 10ms threshold",
            invalidation_time
        );
        println!("Cache invalidation time: {}ms", invalidation_time);
    }

    /// Target: 10s sustained load at 1000 QPS, P95 < 50ms.
    #[tokio::test]
    #[ignore] // Run with: cargo test --release -- --ignored
    async fn bench_sustained_load_1000_qps() {
        let checker = Arc::new(setup_test_checker().await);
        let target_qps = 1000;
        let duration_secs = 10;
        let total_requests = target_qps * duration_secs;

        println!(
            "Starting sustained load test: {} requests at {} QPS",
            total_requests, target_qps
        );

        let start = Instant::now();
        let mut handles = Vec::new();
        let mut latencies = Vec::new();

        for i in 0..total_requests {
            let checker_clone = checker.clone();
            let realm_id = format!("test-realm-{}", i % 10); // 10 different realms
            let user_id = format!("test-user-{}", i % 100); // 100 different users
            let resource = "users".to_string();
            let action = "view".to_string();

            handles.push(tokio::spawn(async move {
                let req_start = Instant::now();
                let _ = checker_clone
                    .check_permission(&realm_id, &user_id, &resource, &action)
                    .await;
                req_start.elapsed().as_millis()
            }));

            tokio::time::sleep(tokio::time::Duration::from_millis(1)).await;
        }

        for handle in handles {
            if let Ok(latency) = handle.await {
                latencies.push(latency);
            }
        }

        let total_time = start.elapsed().as_secs_f64();
        let actual_qps = total_requests as f64 / total_time;

        latencies.sort();
        let p95_index = (latencies.len() as f64 * 0.95) as usize;
        let p95 = latencies[p95_index];

        println!("Actual QPS: {:.2}", actual_qps);
        println!("P95 latency: {}ms", p95);

        assert!(
            actual_qps >= target_qps as f64 * 0.9, // Allow 10% variance
            "Actual QPS {:.2} is below target {}",
            actual_qps,
            target_qps
        );
        assert!(
            p95 < 50,
            "P95 latency {}ms exceeds 50ms threshold",
            p95
        );
    }

    /// Target: > 1000 QPS with max concurrency.
    #[tokio::test]
    #[ignore] // Run with: cargo test --release -- --ignored
    async fn bench_permission_check_throughput() {
        let checker = Arc::new(setup_test_checker().await);
        let duration = std::time::Duration::from_secs(1);

        let start = Instant::now();
        let mut request_count = 0;
        let mut handles = Vec::new();

        while start.elapsed() < duration {
            let checker_clone = checker.clone();
            let realm_id = format!("test-realm-{}", request_count % 10);
            let user_id = format!("test-user-{}", request_count % 100);

            handles.push(tokio::spawn(async move {
                let _ = checker_clone
                    .check_permission(&realm_id, &user_id, "users", "view")
                    .await;
            }));

            request_count += 1;
        }

        for handle in handles {
            let _ = handle.await;
        }

        let actual_duration = start.elapsed();
        let qps = request_count as f64 / actual_duration.as_secs_f64();

        println!("Requests completed: {}", request_count);
        println!("Throughput: {:.2} QPS", qps);

        assert!(
            qps >= 1000.0,
            "Throughput {:.2} QPS is below target 1000 QPS",
            qps
        );
    }
}
