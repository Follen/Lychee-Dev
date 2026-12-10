//! Platform-specific publishing adapters.

macro_rules! platform_identity_and_readback {
    ($platform:ident) => {
        fn id(&self) -> crate::PlatformId {
            crate::PlatformId::$platform
        }

        fn binding(&self) -> &str {
            &self.binding
        }

        async fn readback(
            &self,
            operation: &crate::Operation,
            receipt: Option<&crate::Receipt>,
        ) -> Result<crate::Readback, crate::PublishError> {
            self.readback_with_diagnostic(operation, receipt)
                .await
                .map(|outcome| outcome.readback)
        }
    };
}

pub mod blackbox;
pub mod cos;
pub mod curseforge;
pub mod dd;
pub mod modus;
pub mod newbee;

mod archive;
pub(crate) mod http;
