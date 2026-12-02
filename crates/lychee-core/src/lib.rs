//! Shared Lychee Dev command contracts and output-path validation.

mod envelope;
mod path;
mod product;

pub use envelope::{Envelope, ErrorDetail, ExitCode, ResponseMeta, ResultSchema};
pub use path::{
    PathSafetyError, canonical_install_hash, default_live_state_dir, default_publish_journal_dir,
    display_path, ensure_disjoint_roots, lycheedev_cache_root, lycheedev_home,
    lycheedev_state_root, replace_output, safe_output_path,
};
pub use product::{
    ChannelCatalog, ChannelId, ChannelResolveError, ChannelSpec, ProductCatalog, ProductId,
    ProductResolveError, ProductSpec, fuzzy_suggest, resolve_channel, resolve_product,
};
