# 计划：内置 moka 内存缓存后端，抽象并可选移除 Redis

> 状态：**已归档（非权威）**——2026-12-23 执行完成的一次性实施计划，保留为设计记录（执行记录见文末 §8）。当前权威表述见 `backend/README.md`「缓存后端」节与 docs-web 配置/部署教程；文内实现行号与调用点快照随代码演进不再维护，不作为现状依据。

## 1. 目标与动机

为 Herald 后端提供"无 Redis 运行模式"：用进程内缓存（moka）替代 Redis，方便：

- 本地开发 / 测试不再强制依赖 Redis 服务
- 单实例轻量化部署（少一个组件）

关键约束：**Redis 的各项能力（包括 Redis Function）必须抽象成语义化的统一接口**，而不是让调用点继续直接绑 Redis 命令。两种后端语义必须等价，尤其是原子性。

## 2. 现状盘点（2026-12-23 已核实）

- Redis 是 workspace 依赖（`backend/Cargo.toml:137`），直接使用的 crate：`infra`、`core`、`domain`、`api-base`、`api-auth`、`api-admin`、`api-oauth`、`api-ext`、`api`、`test-support`、`integration-tests`。`worker`、`api-billing`、`api-mcp`、`api-points` 不直接依赖。
- 连接管理：`backend/infra/src/redis/`（`RedisConnectionManager` 带 DB 隔离、`DistributedLock` 用 SET NX EX、`RedisError`）。
- `AppState`（`backend/api-base/src/application/http/state.rs:144`）直接持有 `redis_manager: RedisConnectionManager`；全仓库 `redis_manager.get()` 裸调用约 18 处（OTP、TOTP replay、browser token、mailflow、OAuth device flow、identity middleware 等）。
- Redis 绑定的 infra 服务（以具体类型出现在 AppState 泛型参数中）：`RedisPermissionChecker`、`RedisCache`（authorization）、`RedisOrgAuthorizationChecker`、`RedisBrowserTokenService`、`ApiKeyCache`、`RedisIdempotencyStore`。
- **限流用 Redis Function**：`backend/api-base/src/application/http/rate_limit.rs:55-90`，Lua 库 `herald_rate_limit` 的 `rate_limit_check`（`incr` + 首次递增时 `expire`，原子），启动时 `FUNCTION LOAD REPLACE` 注册（`init_rate_limit_function`），调用走 `FCALL`。
- 分布式锁：`backend/infra/src/redis/distributed_lock.rs`，SET NX EX。
- set 操作仅集中在 `backend/infra/src/authentication/mod.rs:1413-1583`（会话族 `smembers`/`srem`）。
- 命令面：`get`/`set_ex`/`del` 为主，少量 `expire`/`ttl`/`incr`。
- 配置：TOML（`backend/config/config.toml` 等），`[redis] url` 节，`ApiConfig::load`（`backend/api-base/src/config.rs`）。
- 测试：`backend/test-support/src/auth_schema_test_context.rs` 用 Redis DB 1 做隔离。
- **moka 0.12（features=["future"]）已在 workspace**（`backend/Cargo.toml:160`，`infra-wechatpay` 已在用）。
- **仓库不使用 `async_trait`**——抽象方式要避开 `dyn` 异步 trait 的 dyn-compatibility 问题。

## 3. 设计方案

### 3.1 核心抽象：enum 派发的 `CacheBackend`

在 `backend/infra/src/cache/`（新模块，命名遵循现有模块风格）定义：

```rust
pub enum CacheBackend {
    Redis(RedisConnectionManager),
    Memory(MokaCacheStore),
}
```

配套错误类型（或复用/泛化 `RedisError`）。

选 enum 派发而非 `Arc<dyn Trait>` 的理由：仓库无 `async_trait`，原生 AFIT 不能做 dyn；enum 是零依赖、具体类型，可直接放进 AppState 与各服务，不需要给现有泛型服务（如 `PermissionChecker<...>`）增加第二个类型参数矩阵。若实施中发现某服务已按 trait-object 模式装配（如 `ldap_authenticator` 那样 `Arc<dyn ...>`），按该处现有模式办，并在总结中说明（Rule 4：发现冲突明说，不混着来）。

### 3.2 接口清单（按实际用量，不加投机 API）

至少覆盖：

- 基本 KV：`get`、`set_ex`、`del`、`expire`、`ttl`
- **原子限流**：`incr_with_window(key, window_secs) -> (allowed, current)` 之类的一次调用语义（返回值形态按现有 `FCALL` 返回对齐）。Redis 实现继续用现有 Redis Function（保留 Lua 与 `FUNCTION LOAD` 注册，不改 Redis 侧行为）；moka 实现必须在进程内原子完成"incr + 首次递增设置过期窗口"——用 moka 的 entry API（`entry(...).and_compute_with`）或 `Arc<Mutex>/原子类型` 持计数 + 过期时间，**禁止 get+set 两步拼凑**。语义为固定窗口：窗口内计数递增，窗口过期后归零重来；不得变成滑动过期。
- set 操作：`smembers`/`srem`（如 `sadd` 实际未用就不加）。moka 侧用 `Arc<Mutex<HashMap<String, HashSet<String>>>>` 或 moka 存 `Arc<Mutex<HashSet>>` 值即可，量小（会话族）。
- 分布式锁：保留 `DistributedLock` 接口，新增进程内实现（如按 key 的 `tokio::sync::Mutex` 池 / `Arc<Mutex<HashMap>>`）。文档注明 memory 模式下锁仅进程内有效。

### 3.3 配置开关

`backend/api-base/src/config.rs` 新增：

```toml
[cache]
backend = "redis"   # "redis"（默认）| "memory"
```

- 默认 `redis`，**不改变任何现有部署的行为**（假设 1，若被认为应默认 memory 请停下来在总结里说明理由而不是擅自改）。
- `backend = "memory"` 时：不创建 `RedisConnectionManager`、不 `FUNCTION LOAD`、不因 Redis 不可达报错；`[redis] url` 可缺省。
- 环境变量/其他配置文件（`demo.toml`、`production.toml`）同步加示例注释。

### 3.4 装配与调用点改造

- AppState 中 `redis_manager` 字段改为（或新增）`cache: CacheBackend`（或 `Arc<CacheBackend>`）按现有字段风格定；保留哪些旧字段以"改造后无人再用"为界，删干净（Rule 3：清理自己的改动范围内的过渡物）。
- 上述 Redis 绑定的 infra 服务（`RedisPermissionChecker` 等）：内部从持有 Redis 连接改为持有 `CacheBackend`，对外 API 尽量不变，减小调用点震动。
- 18 处 `redis_manager.get()` 裸调用逐一迁移到 `CacheBackend` 方法。
- `init_rate_limit_function` 仅在 redis 后端时执行。
- `worker`、`test-support`、`integration-tests`：test-support 增加按后端构建测试上下文的能力；memory 模式下测试无需起 Redis。

### 3.5 文档

- `backend/README.md`：缓存后端一段（两种模式、如何切换）。
- 配置示例与 `docker/README.md`：轻量部署说明（memory 模式可去掉 redis 服务）。
- 明确限制写入文档：**memory 模式单进程内有效、多实例间不共享、无持久化、重启即失、分布式锁退化为进程内锁**。适合开发/测试/单实例轻量部署；生产多实例仍应用 Redis。

## 4. 实施步骤（每步后做 checkpoint：完成了什么 / 验证了什么 / 还剩什么）

1. 通读本计划 + `backend/README.md` + 相关模块 README + `scripts/index.md`（跑测试前必读）。
2. 建 `infra/src/cache/` 模块：`CacheBackend` enum + Redis 实现（包装现有 manager，把现有命令搬进来）+ moka 实现 + 单元测试（见 §5）。
3. config 增加 `[cache] backend`；启动装配按后端二选一构建；redis 后端行为不变（用现有测试回归验证）。
4. 迁移 Redis 绑定的 6 个 infra 服务到 `CacheBackend`。
5. 迁移 18 处裸调用 + rate_limit 改走 `incr_with_window`（Redis 侧仍走 FCALL，Lua 原样保留）。
6. 分布式锁进程内实现 + 接入。
7. test-support / integration-tests 支持 memory 后端；补测试。
8. 文档更新（§3.5）。
9. 全量验证 + 最终总结。

若单次跑不完全部步骤：按上述顺序交付已验证的前缀步骤，总结里明确"做到第几步、剩余步骤"，不得留"改了一半既不能编过又没说明"的状态。

## 5. 测试计划（验证意图，Rule 5）

- **双后端语义等价**：同一套 trait 级测试分别跑 Redis 与 moka 实现（get/set_ex/del/expire/ttl、set ops）。
- **限流窗口语义**（这是 Redis Function 抽象的核心验收点）：
  - 首次递增设置过期窗口（Redis 侧对应现有 `test_rate_limit_expire_set_on_first_increment`）；
  - 窗口内多次递增不重置过期时间（固定窗口，不是滑动）；
  - 超限返回拒绝、窗口过后恢复；
  - 并发递增计数无丢失（moka 侧用并发任务验证原子性）。
- **memory 模式独立性**：无 Redis 时启动 + 走通至少一条认证相关流程（OTP 或 browser token 相关现有测试在 memory 上下文跑）。
- **redis 模式回归**：现有测试按 `scripts/index.md` 的方式运行，不因改造而挂。
- 测试运行方式严格按 `scripts/index.md`；跑之前先读。

## 6. 验收标准

- `backend = "memory"` 时不依赖任何 Redis 服务即可启动并通过 §5 测试。
- `backend = "redis"`（含缺省）行为与改造前一致，现有测试通过。
- 无调用点再直接依赖 `redis::AsyncCommands`（除 `infra/src/cache/` 的 Redis 实现内部与 `infra/src/redis/` 本身）。
- 文档更新到位，限制写清楚。
- 最终总结包含：改动清单、测试命令与输出摘要、假设与取舍（Rule 1/4）、未尽事项。

## 7. 开放问题（执行时按注明的默认处理，并在总结中报告）

- `domain`/`core` crate 里的 redis 依赖是什么形态（编译层面直接用还是仅传递）——执行时核实，若只是传递依赖则不必动。
- `production.toml` 是否要加 `[cache]` 节示例——加（注释形式），默认值不变。

## 8. 执行记录（2026-12-23）

### 8.1 与计划的偏差 / 执行中发现（Rule 1/4）

1. **Redis Function 库实际有 4 个**（计划只点名 rate_limit）：`herald_rate_limit`（api-base）、`herald_idempotency`（infra/points）、`herald_authentication`（browser-token 家族 + reauth，7 个函数）、`herald_device`（api-oauth 设备流状态机，3 个函数）。全部保持 Lua 原样作为 Redis 实现，memory 侧以 Rust 镜像实现。
2. **抽象形态**：`CacheBackend` enum 承载全部语义化原语（get/set_ex/del/get_del/incr/expire/ttl/exists/check_rate_limit/consume_replay_guard/set_if_absent/set_batch_ex/sadd/srem/smembers/scan_keys/delete_keys）。计划中的 `incr_with_window` 落地为 `check_rate_limit(key, limit, window) -> (allowed, current)`——Redis 侧原样 FCALL，memory 侧 moka entry 原子计算。TOTP 重放 Lua 落地为 `consume_replay_guard`（按 code 前缀匹配重放，非整值）。
3. **认证子系统用独立 enum**：`BrowserTokenStore`/`ReauthStore`（infra/src/authentication/mod.rs）在 Redis/Memory 两个实现间派发，Memory 侧是 Lua 决策树的 Rust 镜像 + flow lock。其余服务（RedisCache/ApiKeyCache/RedisIdempotencyStore/RedisPasskeyChallengeStore）改为内部持有 CacheBackend，名称保留以控制波及面（已知技术债：名称含 "Redis" 但已后端无关，待后续重命名）。
4. **moka future Cache 的同步 `insert` 只进写队列**，不保证读立即可见——memory 写路径统一走 entry API（`and_compute_with`）。
5. **KEEPTTL 语义**：memory 侧以"读剩余 TTL + ceil 秒重写"近似（每次重写 ≤1s 漂移）；真实期限（absolute_expires_at_ts 等）都在记录 JSON 内显式校验，不影响语义。
6. `ApplicationServiceBuilder.with_redis` 参数在 builder 内从未使用（`let _redis_client`），按 Rule 3 一并删除。

### 8.2 验证结果

- 编译：workspace（含 tests）0 error / 0 warning；`backend-format-check.py` 通过；核心四 crate（infra/api-base/api-auth/api-oauth）clippy --tests 0 警告（含修除 indexing/arithmetic ratchet 违例）。
- 单元测试：`herald-infra` 144/144（含 20 个 cache/memory 新测试：双后端原语语义、限流固定窗口、并发不丢计数、原子 set_if_absent/GETDEL、TTL 过期、replay-guard 前缀匹配与 TTL 窗口、set_batch_ex；5 个 memory 认证安全语义测试：轮换+重用检测撤销全家、reauth 一次性、consent 范围冻结）。测试抓到并修复一个真 bug：memory 重放守卫只认 `Inserted`，code 更替会被误判重放（已改为 Inserted|ReplacedWith）。
- Redis 模式回归（容器环境）：browser_token 17/17、session 44/44、device_code 16/16、login_scenarios 16/16。
- **memory 模式端到端（无 Redis 配置启动真实服务器）**：/health healthy；admin 登录 → consent 门（consent-restricted 家族创建）→ 受限 session 认证 → 记录 consent（204）→ 重新登录签发完整 token family → 访问令牌认证 → refresh 轮换 → 重放旧 refresh token 被拒（401）→ 整个家族级联死亡（stolen-token 防御在生产路径生效）。
- 配置示例：backend/config/{config,demo,production}.toml、docker/deploy/config.toml + docker-compose.yml 注释说明。
