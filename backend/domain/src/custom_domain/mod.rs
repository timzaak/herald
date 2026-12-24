// Custom-domain host→realm mapping: request-time query surface consumed by the host→realm
// middleware, dynamic CORS, the Caddy ask endpoint and the public resolve endpoint.

mod entities;
pub mod ports;

pub use entities::MappingRow;
pub use ports::CustomDomainMappingRepository;
