use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PaginationRequest {
    pub page: i64,
    pub page_size: i64,
}

impl PaginationRequest {
    pub fn normalize(&self) -> NormalizedPagination {
        let page = if self.page < 0 { 0 } else { self.page };
        let page_size = if self.page_size <= 0 {
            20
        } else {
            self.page_size.min(100)
        };

        NormalizedPagination { page, page_size }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NormalizedPagination {
    pub page: i64,
    pub page_size: i64,
}

pub fn calculate_total_pages(total_count: i64, page_size: i64) -> i64 {
    if page_size > 0 {
        // i64::div_ceil is still unstable; hop through u64 where it is not.
        u64::try_from(total_count.max(0)).map_or(0, |t| t.div_ceil(page_size as u64)) as i64
    } else {
        0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaginationMeta {
    #[schema(example = "0")]
    pub page: i64,
    #[schema(example = "20")]
    pub page_size: i64,
    #[schema(example = "42")]
    pub total_count: i64,
    #[schema(example = "3")]
    pub total_pages: i64,
}
