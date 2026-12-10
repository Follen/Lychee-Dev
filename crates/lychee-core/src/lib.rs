//! Shared Lychee Dev command contracts and output-path validation.

pub mod emulate;
mod envelope;
mod path;
mod product;

pub use envelope::{Envelope, ErrorDetail, EvidenceKind, ExitCode, ResponseMeta, ResultSchema};
pub use path::{
    PathSafetyError, canonical_install_hash, default_emulate_cache_dir, default_emulate_state_dir,
    default_live_state_dir, default_publish_journal_dir, detected_game_roots, display_path,
    ensure_disjoint_roots, is_env_offline, is_offline, is_read_only_mode, lycheedev_cache_root,
    lycheedev_home, lycheedev_state_root, read_bounded, reject_symlink_or_reparse, replace_output,
    safe_cache_output_path, safe_output_path, set_read_only_mode,
};
pub use product::{
    ChannelCatalog, ChannelId, ChannelResolveError, ChannelSpec, ProductCatalog, ProductId,
    ProductResolveError, ProductSpec, fuzzy_suggest, resolve_channel, resolve_product,
};
