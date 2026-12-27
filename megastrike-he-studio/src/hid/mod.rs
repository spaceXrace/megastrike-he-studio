pub mod patcher;
pub mod protocol;
pub mod worker;

pub use patcher::{PatchOptions, build_patched_firmware, sha256_hex};
pub use protocol::{
    ClickIntentConfig, ClickIntentStatus, DeviceMode, G6HeDevice, MouseLiveInfo,
    PureVectorConfig, PureVectorStatus,
};
pub use worker::{HidCmd, HidSnapshot, HidWorker};
