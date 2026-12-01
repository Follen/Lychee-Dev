//! Shared Lychee Dev command contracts and output-path validation.

mod envelope;
mod path;
mod product;

pub use envelope::{Envelope, ErrorDetail, ExitCode, ResponseMeta, ResultSchema};
pub use path::{PathSafetyError, replace_output, safe_output_path};
pub use product::{
    ProductCatalog, ProductId, ProductResolveError, ProductSpec, fuzzy_suggest, resolve_product,
};
