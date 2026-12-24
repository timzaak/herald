use axum::extract::State;
use std::sync::Arc;

use herald_core::application::ApplicationService;

pub type AppStateExtractor = State<Arc<ApplicationService>>;
