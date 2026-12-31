//! Whether a file kept by iCloud, OneDrive and the like is on this device.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudState {
    OnlineOnly,
    /// To be kept on this device, but not downloaded yet.
    Waiting,
    OnDevice,
    /// On this device, and never removed to free up space.
    AlwaysKept,
}

impl CloudState {
    pub fn label(self) -> &'static str {
        match self {
            Self::OnlineOnly => "Online only",
            Self::Waiting => "Waiting to download",
            Self::OnDevice => "On this device",
            Self::AlwaysKept => "Always kept on this device",
        }
    }
}

const OFFLINE: u32 = 0x1000;
const RECALL_ON_OPEN: u32 = 0x4_0000;
const PINNED: u32 = 0x8_0000;
const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

/// The state of an item in a cloud folder, from its file attributes.
/// A folder that is on this device can still hold online-only files, so it has none.
pub fn cloud_state(attrs: u32, is_dir: bool) -> Option<CloudState> {
    let online = attrs & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0;
    match (online, attrs & PINNED != 0) {
        (true, _) if is_dir => Some(CloudState::OnlineOnly),
        (false, _) if is_dir => None,
        (true, true) => Some(CloudState::Waiting),
        (true, false) => Some(CloudState::OnlineOnly),
        (false, true) => Some(CloudState::AlwaysKept),
        (false, false) => Some(CloudState::OnDevice),
    }
}

/// Whether `dir` is in a folder that a cloud app keeps in sync.
#[cfg(windows)]
pub fn in_cloud_folder(dir: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Storage::CloudFilters::{
        CfGetSyncRootInfoByPath, CF_SYNC_ROOT_BASIC_INFO, CF_SYNC_ROOT_INFO_BASIC,
    };

    let mut info = CF_SYNC_ROOT_BASIC_INFO::default();
    unsafe {
        CfGetSyncRootInfoByPath(
            &HSTRING::from(dir),
            CF_SYNC_ROOT_INFO_BASIC,
            &mut info as *mut _ as *mut _,
            std::mem::size_of_val(&info) as u32,
            None,
        )
        .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_tell_where_a_file_is() {
        // As seen on real iCloud Photos files: 0x480020 and 0x80020.
        assert_eq!(cloud_state(0x48_0020, false), Some(CloudState::Waiting));
        assert_eq!(cloud_state(0x8_0020, false), Some(CloudState::AlwaysKept));
        assert_eq!(cloud_state(0x40_0020, false), Some(CloudState::OnlineOnly));
        assert_eq!(cloud_state(0x50_1020, false), Some(CloudState::OnlineOnly));
        assert_eq!(cloud_state(0x20, false), Some(CloudState::OnDevice));
    }

    #[test]
    fn a_folder_shows_only_that_it_is_online() {
        assert_eq!(cloud_state(0x4_0010, true), Some(CloudState::OnlineOnly));
        assert_eq!(cloud_state(0x10, true), None);
        assert_eq!(cloud_state(0x8_0010, true), None);
    }

    #[cfg(windows)]
    #[test]
    fn an_ordinary_folder_is_not_in_the_cloud() {
        assert!(!in_cloud_folder(env!("CARGO_MANIFEST_DIR")));
        assert!(!in_cloud_folder(r"C:\no such folder"));
    }
}
