pub mod os_debounce;
pub mod patcher;
pub mod protocol;
pub mod worker;

pub use os_debounce::{
    LibinputDebounceState, detect_libinput_debounce, set_libinput_debounce_disabled,
};
pub use patcher::{PatchOptions, build_patched_firmware, sha256_hex};
pub use protocol::{
    ClickIntentConfig, ClickIntentStatus, DeviceMode, G6HeDevice, MouseLiveInfo,
    PureVectorConfig, PureVectorStatus,
};
pub use worker::{HidCmd, HidSnapshot, HidWorker};
