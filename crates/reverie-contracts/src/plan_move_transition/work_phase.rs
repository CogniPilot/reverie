//! Ordered phases shared by cursor validation and target provisioning.
use super::{INVALID, Object, Result, phase};

macro_rules! phases {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
        pub enum WorkPhase { $($variant),+ }

        impl WorkPhase {
            pub(super) fn read(row: &Object) -> Result<Self> {
                match phase(row).as_str() {
                    $($name => Ok(Self::$variant),)+
                    _ => Err(INVALID),
                }
            }

            pub(super) fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name,)+ }
            }
        }
    };
}

phases!(
    Staged => "staged",
    OfficeIssued => "office-issued",
    OfficeReady => "office-ready",
    PoolIssued => "pool-issued",
    PoolReady => "pool-ready",
    DestinationIssued => "destination-issued",
    DestinationReady => "destination-ready",
    StartIssued => "start-issued",
    ContainerRunning => "container-running",
    ResourcesIssued => "resources-issued",
    ResourcesReady => "resources-ready",
    IdentityIssued => "identity-issued",
    IdentityReady => "identity-ready",
    ProviderIssued => "provider-issued",
    Ready => "ready",
);
