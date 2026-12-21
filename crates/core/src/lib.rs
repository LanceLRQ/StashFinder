pub mod assets;
pub mod browse;
pub mod file_operations;
pub mod index;
pub mod search;
pub mod tasks;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const PROTOCOL_VERSION: u32 = 24;
pub const PAGE_BUDGET: usize = 16 * 1024;
// One scan result can contain three UTF-16 path IDs encoded as JSON byte arrays.
// Keep ordinary pages small, but allow a single long record and its directory context.
pub const MAX_FRAME: usize = 2 * 1024 * 1024;
pub const SNAPSHOT_EXPIRED: &str = "设备快照已更新，请刷新";
pub const SEARCH_SNAPSHOT_EXPIRED: &str = "搜索结果已过期，请重新搜索";
pub const SEARCH_CATALOG_LOADING: &str = "正在读取资产目录，请稍后搜索";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    pub id: u64,
    pub action: Action,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Status,
    LibraryInfo,
    Page {
        version: Option<u64>,
        offset: usize,
    },
    Refresh,
    Register {
        version: u64,
        candidate_id: String,
        name: String,
        allow_weak: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_index: Option<bool>,
    },
    Retry {
        version: u64,
        partition_id: String,
        candidate_id: String,
    },
    Rename {
        partition_id: String,
        name: String,
    },
    Unregister {
        partition_id: String,
    },
    IndexStart {
        partition_id: String,
        mode: index::IndexMode,
    },
    TaskCancel {
        id: String,
    },
    TaskRetry {
        id: String,
    },
    TaskPage {
        version: Option<u64>,
        offset: usize,
    },
    TaskOverview {
        version: Option<String>,
        offset: usize,
    },
    WaitForIndexChange {
        after: Option<u64>,
    },
    AutoUpdate {
        enabled: bool,
    },
    PartitionPause {
        partition_id: String,
        paused: bool,
    },
    IndexState {
        partition_id: String,
    },
    SearchStart(index::SearchRequest),
    Directory(browse::DirectoryRequest),
    SearchPage {
        id: u64,
        offset: usize,
    },
    SearchCancel {
        id: u64,
    },
    SearchReselect {
        id: u64,
        previous: u64,
        offset: usize,
    },
    SearchBatch {
        id: u64,
        offset: usize,
        limit: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait_ms: Option<u64>,
    },
    FileSelectionBegin(file_operations::SelectionOrigin),
    FileRecordsBegin(file_operations::SelectionOrigin),
    FileSelectionAdd {
        id: u64,
        chunk: file_operations::SelectionChunk,
    },
    FileSelectionSeal {
        id: u64,
    },
    FileSelectionPage {
        id: u64,
        offset: usize,
    },
    FileSelectionCancel {
        id: u64,
    },
    FileDestination(file_operations::EntryRef),
    FileInspect(file_operations::EntryRef),
    FilePreview {
        reference: file_operations::EntryRef,
        expected: Box<index::SearchRow>,
    },
    ThumbnailReview(Vec<file_operations::ThumbnailProof>),
    ThumbnailBegin(file_operations::ThumbnailScope),
    ThumbnailPage {
        id: u64,
        offset: Option<usize>,
    },
    ThumbnailEnd {
        id: u64,
    },
    VideoAnalysis {
        reference: file_operations::EntryRef,
        result: Option<file_operations::VideoFinding>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Reply {
    pub version: u32,
    pub id: u64,
    pub body: Response,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Response {
    Status(Status),
    LibraryInfo {
        path: std::path::PathBuf,
        preferences: Option<String>,
    },
    Page(Box<Page>),
    Accepted,
    Index(index::IndexStatus),
    SearchStarted(u64),
    SearchPosition(Option<usize>),
    Directory(Box<browse::DirectoryPage>),
    SearchPage(Box<index::SearchPage>),
    Tasks(Box<tasks::TaskPage>),
    TaskOverview(Box<tasks::TaskOverviewPage>),
    IndexVersion(u64),
    SelectionStarted(u64),
    SelectionCount(usize),
    SelectionPage(Box<file_operations::SelectionPage>),
    FileTarget(Box<file_operations::PreparedTarget>),
    VisualRecord(Box<file_operations::VisualRecord>),
    ThumbnailReview(Vec<Option<bool>>),
    ThumbnailStarted(u64),
    ThumbnailCounting,
    ThumbnailCount(usize),
    ThumbnailPage(Box<file_operations::ThumbnailPage>),
    VideoAnalysis {
        file: Box<file_operations::ResolvedEntry>,
        finding: Option<file_operations::VideoFinding>,
    },
    AnalysisOffline,
    AnalysisBusy,
    Error(String),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Page {
    pub version: u64,
    pub busy: bool,
    pub error: Option<String>,
    pub asset: Option<assets::Asset>,
    pub candidate: Option<assets::Candidate>,
    pub next: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub version: u32,
    pub id: u64,
    pub process_id: u32,
    pub mode: String,
    pub registered_partitions: u32,
}

pub fn validate_request(request: &Request) -> Result<()> {
    ensure!(
        request.version == PROTOCOL_VERSION,
        "unsupported protocol version"
    );
    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>> {
    let length = reader.read_u32_le().await? as usize;
    ensure!(length > 0 && length <= MAX_FRAME, "invalid frame size");
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).await?;
    Ok(bytes)
}

pub async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, data: &[u8]) -> Result<()> {
    ensure!(
        !data.is_empty() && data.len() <= MAX_FRAME,
        "invalid frame size"
    );
    writer.write_u32_le(data.len() as u32).await?;
    writer.write_all(data).await?;
    writer.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_protocol_mismatch_and_unknown_actions() {
        let request = Request {
            version: 99,
            id: 7,
            action: Action::Status,
        };
        assert!(validate_request(&request).is_err());
        assert!(
            serde_json::from_str::<Request>(r#"{"version":1,"id":1,"action":"copy_file"}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<Request>(
                r#"{"version":1,"id":1,"action":"status","path":"C:\\"}"#
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn rejects_oversize_before_allocating_and_truncated_frames() {
        assert!(
            read_frame(&mut &(u32::MAX.to_le_bytes())[..])
                .await
                .is_err()
        );
        assert!(read_frame(&mut &[4, 0, 0, 0, 1][..]).await.is_err());
        assert!(read_frame(&mut &[0, 0, 0, 0][..]).await.is_err());
    }

    #[tokio::test]
    async fn round_trips_a_bounded_frame() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, b"hello").await.unwrap();
        assert_eq!(read_frame(&mut bytes.as_slice()).await.unwrap(), b"hello");
        assert!(
            write_frame(&mut bytes, &vec![0; MAX_FRAME + 1])
                .await
                .is_err()
        );
    }
}
