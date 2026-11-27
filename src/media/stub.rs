//! 非 Windows 平台无系统媒体会话，恒无结果。
//!
//! 保留同名入口以免上层出现分支差异。

use super::Snapshot;

pub fn snapshot() -> Option<Snapshot> {
    None
}
