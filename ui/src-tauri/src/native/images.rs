use super::*;
use crate::visuals::{
    self, Image, Kind, Paths,
    batch::{self, BatchOptions, BatchState},
};
use anyhow::Context;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    sync::Arc,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};

pub(super) const REBUILD_THUMBNAIL: usize = 320;
pub(super) const KEEP_THUMBNAIL: usize = 321;
type Key = (TabId, u64, usize);
// A refresh may advance the revision while extraction is in progress. Keep the
// request for the same visible entry, but publish only against its full version.
#[derive(Clone, Hash, PartialEq, Eq)]
struct PendingKey {
    position: usize,
    filesystem: String,
    generation: String,
    entry: Vec<u8>,
}
// The list generation already distinguishes icon sizes and display DPI.
fn type_key(name: &str, folder: bool) -> String {
    if folder {
        return "/".into();
    }
    std::path::Path::new(name)
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}
fn needs_file_image(extension: &str, online: bool, grid: bool) -> bool {
    if extension == "/" {
        return online;
    }
    grid || online
        && matches!(
            extension,
            "exe" | "lnk" | "ico" | "url" | "scr" | "cpl" | "cur" | "ani" | "appref-ms"
        )
}
// Revision belongs to the whole volume. Only the file itself, its generation
// and its availability determine whether a loaded image is still usable.
type EntryIconKey = (
    String,
    String,
    String,
    stashfinder_core::index::SearchRow,
    bool,
);
fn entry_key(record: &operations::FileRecord) -> EntryIconKey {
    (
        record.reference.partition_id.clone(),
        record.reference.filesystem_id.clone(),
        record.reference.generation.clone(),
        record.row.clone(),
        record.online,
    )
}
type PreviewIdentity = (EntryIconKey, String, bool, Option<u64>, bool);

#[derive(Default)]
pub(super) struct Images {
    list: Cell<HIMAGELIST>,
    size: Cell<i32>,
    pixel_size: Cell<i32>,
    generation: Cell<u64>,
    entry_icons: RefCell<HashMap<EntryIconKey, i32>>,
    free_slots: RefCell<Vec<i32>>,
    pending: RefCell<HashMap<PendingKey, String>>,
    pending_types: RefCell<HashSet<String>>,
    type_icons: RefCell<HashMap<String, i32>>,
    queued: Cell<bool>,
    dirty: RefCell<HashSet<i32>>,
    bitmap: Cell<HBITMAP>,
    preview_raster: RefCell<Option<Raster>>,
    preview_key: Cell<Option<Key>>,
    preview_identity: RefCell<Option<PreviewIdentity>>,
    preview_request: RefCell<Option<String>>,
    sequence: Cell<u64>,
    idle_check: Cell<Option<std::time::Instant>>,
    pub(super) batch_line: RefCell<String>,
}
impl Drop for Images {
    fn drop(&mut self) {
        let list = self.list.get();
        let bitmap = self.bitmap.get();
        // SAFETY: The owner window has been destroyed, and these handles were allocated by Images.
        unsafe {
            if !list.is_invalid() {
                let _ = ImageList_Destroy(Some(list));
            }
            if !bitmap.is_invalid() {
                let _ = DeleteObject(bitmap.into());
            }
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "runs an isolated Win32 list and the local Shell icon provider"]
fn visible_type_icons() -> Result<()> {
    use stashfinder_core::index::{SearchHit, SearchRow};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir()?;
    // SAFETY: This test owns the hidden window, controls and message loop on one thread.
    unsafe {
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES
                | ICC_TAB_CLASSES
                | ICC_TREEVIEW_CLASSES
                | ICC_PROGRESS_CLASS
                | ICC_BAR_CLASSES,
        })
        .ok()?;
        let instance = instance()?;
        chrome::register_classes(instance)?;
        inspector::register_inspector_class(instance)?;
        let name = w!("StashFinderIconTest");
        assert_ne!(
            RegisterClassW(&WNDCLASSW {
                hInstance: instance,
                lpszClassName: name,
                lpfnWndProc: Some(window_proc),
                ..Default::default()
            }),
            0
        );
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            name,
            name,
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            1400,
            3000,
            None,
            None,
            Some(instance),
            None,
        )?;
        let root = dir.path().to_path_buf();
        let app = Rc::new(Desktop::new(
            hwnd,
            root.clone(),
            root.clone(),
            LayoutPrefs::load(&root),
            None,
        )?);
        DESKTOP.set(Some(app.clone()));
        let prefs = Preferences::default();
        let mut search = Search::new("fixture".into(), &prefs);
        search.total = 40;
        for i in 0..40usize {
            let ext = ["txt", "png", "pdf", "mp4", "zip"][i % 5];
            let file = SearchRow {
                entry: vec![i as u8],
                object: vec![i as u8],
                parent: vec![],
                name: format!("file-{i}.{ext}"),
                path: "test".into(),
                kind: "file".into(),
                attributes: 0,
                size: Some("20".into()),
                created: None,
                modified: None,
                content_version: None,
            };
            search.rows.insert(
                i,
                SearchHit {
                    duplicate_group: None,
                    hard_link: false,
                    filesystem_id: "fs".into(),
                    partition_id: "p".into(),
                    partition_name: "test".into(),
                    connection: "offline".into(),
                    mounts: vec![],
                    generation: 1,
                    revision: 1,
                    partial: false,
                    indexed_at: None,
                    needs_validation: false,
                    file,
                },
            );
        }
        app.tabs
            .borrow_mut()
            .add(Page::Search(Box::new(search)), &prefs);
        app.rebuild_tabs();
        app.layout();
        let mut cold = vec![];
        let mut warm = vec![];
        for _ in 0..10 {
            app.set_images(0);
            let start = Instant::now();
            app.present(true);
            place(app.list, 0, 0, 1200, 3200);
            assert!(app.visible_range().1 >= 40, "{:?}", app.visible_range());
            let mut tick = start;
            while (0..40).any(|i| app.row_image(i) <= 0) {
                if tick.elapsed() >= Duration::from_millis(250) {
                    app.images_tick();
                    tick = Instant::now();
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                assert!(start.elapsed().as_secs() < 6);
                std::thread::sleep(Duration::from_millis(1));
            }
            cold.push(start.elapsed().as_micros());
            let start = Instant::now();
            app.present(false);
            assert!((0..40).all(|i| app.row_image(i) > 0));
            warm.push(start.elapsed().as_micros());
        }
        cold.sort_unstable();
        warm.sort_unstable();
        let icons = (0..40).map(|i| app.row_image(i)).collect::<HashSet<_>>();
        eprintln!(
            "40 rows, slots={}, cold_us={cold:?}, warm_us={warm:?}",
            icons.len()
        );
        // A partial repaint must not hide the rest of the grid from thumbnail loading
        // or from the next directory's redraw.
        app.set_view(crate::preferences::FileView::Large);
        place(app.list, 0, 0, 1000, 480);
        let hint = NMLVCACHEHINT {
            hdr: NMHDR {
                hwndFrom: app.list,
                idFrom: 230,
                code: LVN_ODCACHEHINT,
            },
            iFrom: 1,
            iTo: 1,
        };
        app.files_notify(&hint.hdr, LPARAM((&raw const hint) as isize));
        let visible = app.visible_range();
        let loaded = app.record(1).unwrap();
        app.images
            .entry_icons
            .borrow_mut()
            .insert(entry_key(&loaded), 91);
        // Keep the async queue in flight until the next message pump.
        app.load_images();
        let pending = app
            .images
            .pending
            .borrow()
            .values()
            .next()
            .cloned()
            .unwrap();
        {
            let mut tabs = app.tabs.borrow_mut();
            tabs.active_mut().epoch += 1;
            let Page::Search(search) = &mut tabs.active_mut().pane else {
                unreachable!()
            };
            for hit in search.rows.values_mut() {
                hit.revision += 1;
            }
        }
        app.load_images();
        let kept = app
            .images
            .pending
            .borrow()
            .values()
            .any(|id| id == &pending);
        let reused = app.row_image(1);
        if let Page::Search(search) = &mut app.tabs.borrow_mut().active_mut().pane {
            search.rows.get_mut(&1).unwrap().file.size = Some("21".into());
        }
        let stale = app.row_image(1);
        send(app.list, LVM_ENSUREVISIBLE, 39, 0);
        let scrolled = app.visible_range();
        app.load_images();
        let cancelled = !app
            .images
            .pending
            .borrow()
            .values()
            .any(|id| id == &pending);
        // Switching to a short tab must restore even the clipped part of the first row.
        place(hwnd, 0, 0, 1000, 650);
        app.tabs.borrow_mut().active_mut().layout = crate::preferences::FileView::Large;
        app.present(true);
        app.apply_selection(&Selection::Positions(vec![39]));
        send(app.list, LVM_ENSUREVISIBLE, 39, 0);
        let scroll_y = || {
            let mut origin = POINT::default();
            send(app.list, LVM_GETORIGIN, 0, (&raw mut origin) as isize);
            origin.y
        };
        let before_switch = scroll_y();
        app.activate(0);
        app.activate(1);
        let after_switch = scroll_y();
        let selected = app.single();
        app.snapshot
            .borrow_mut()
            .assets
            .push(serde_json::from_value(serde_json::json!({
                "registration": {
                    "disk_id": "disk", "partition_id": "p", "filesystem_id": "fs",
                    "name": "C", "revision": 1, "state": "ready",
                    "observation": { "candidate_id": "disk", "mounts": [],
                        "identity": { "layout": { "kind": "unknown" } } }
                },
                "connection": "online", "mounts": []
            }))?);
        app.tabs
            .borrow_mut()
            .add(Page::Browse(Box::default()), &prefs);
        app.present(true);
        let root = send(app.tree, TVM_GETNEXTITEM, TVGN_ROOT as usize, 0);
        app.changing.set(true);
        send(app.tree, TVM_SELECTITEM, TVGN_CARET as usize, root);
        app.changing.set(false);
        app.snapshot.borrow_mut().version += 1;
        app.rebuild_tree_on_refresh();
        let caret = send(app.tree, TVM_GETNEXTITEM, TVGN_CARET as usize, 0);
        app.snapshot.borrow_mut().assets.clear();
        app.rebuild_tree_on_refresh();
        let removed = send(app.tree, TVM_GETCOUNT, 0, 0);
        app.set_images(0);
        DESKTOP.set(None);
        DestroyWindow(hwnd)?;
        assert_eq!(icons.len(), 5);
        assert_eq!(
            reused, 91,
            "an unrelated index change discarded a loaded thumbnail"
        );
        assert_ne!(stale, 91, "changed files must reload their thumbnail");
        assert!(
            kept,
            "a refresh of unchanged visible files cancelled the queued preview"
        );
        assert!(cancelled, "off-screen requests must leave the queue");
        assert!(before_switch > 0);
        assert_eq!(selected, Some(39));
        assert_eq!(
            after_switch, before_switch,
            "lost grid position on tab switch"
        );
        assert_ne!(root, 0);
        assert_eq!(caret, root, "asset polling replaced the unchanged tree");
        assert_eq!(removed, 0, "removed partition still in tree");
        assert_eq!(visible.0, 0);
        assert!((6..40).contains(&visible.1), "visible range {visible:?}");
        assert!(
            scrolled.0 > 0 && scrolled.1 >= 40,
            "scrolled range {scrolled:?}"
        );
    }
    Ok(())
}

struct Raster {
    width: usize,
    height: usize,
    channels: usize,
    data: Vec<u8>,
}
fn raster(image: &Image) -> Result<Option<Raster>> {
    let Some(data) = &image.data_url else {
        return Ok(None);
    };
    let bytes = STANDARD.decode(
        data.strip_prefix("data:image/png;base64,")
            .context("图片格式无效")?,
    )?;
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let (width, height) = reader.info().size();
    ensure!(
        (1..=1024).contains(&width) && (1..=1024).contains(&height),
        "图片尺寸无效"
    );
    let mut buffer = vec![0; reader.output_buffer_size().context("图片过大")?];
    let info = reader.next_frame(&mut buffer)?;
    let channels = info.color_type.samples();
    buffer.truncate(info.buffer_size());
    Ok(Some(Raster {
        width: width as usize,
        height: height as usize,
        channels,
        data: buffer,
    }))
}

fn bitmap(
    image: &Raster,
    size: i32,
    background: windows::Win32::Foundation::COLORREF,
) -> Result<HBITMAP> {
    let header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut address = std::ptr::null_mut();
    let size = size as usize;
    // SAFETY: GDI allocates a writable DIB section for exactly the specified 32-bit rows.
    let surface =
        unsafe { CreateDIBSection(None, &header, DIB_RGB_COLORS, &mut address, None, 0)? };
    let background = background.0;
    let rgb = [
        background as u8,
        (background >> 8) as u8,
        (background >> 16) as u8,
    ];
    // SAFETY: The allocation above is retained through the entire write.
    let pixels = unsafe { std::slice::from_raw_parts_mut(address.cast::<[u8; 4]>(), size * size) };
    pixels.fill([rgb[2], rgb[1], rgb[0], 255]);
    let factor = image.width.max(image.height);
    let width = (image.width * size / factor).max(1);
    let height = (image.height * size / factor).max(1);
    let left = (size - width) / 2;
    let top = (size - height) / 2;
    for y in 0..height {
        for x in 0..width {
            let position = (y * image.height / height * image.width + x * image.width / width)
                * image.channels;
            let pixel = &image.data[position..position + image.channels];
            let (color, alpha) = match *pixel {
                [v] => ([v, v, v], 255),
                [v, a] => ([v, v, v], a),
                [r, g, b] => ([r, g, b], 255),
                [r, g, b, a] => ([r, g, b], a),
                _ => unreachable!("PNG color channels"),
            };
            let mixed = |i: usize| {
                ((u16::from(color[i]) * u16::from(alpha)
                    + u16::from(rgb[i]) * u16::from(255 - alpha))
                    / 255) as u8
            };
            pixels[(top + y) * size + left + x] = [mixed(2), mixed(1), mixed(0), 255];
        }
    }
    Ok(surface)
}

pub(super) fn batch_status(job: &batch::BatchStatus) -> String {
    let state = match job.state {
        BatchState::Running => "运行中",
        BatchState::Paused => "已暂停",
        BatchState::Offline => "等待分区重连",
        BatchState::WaitingForIndex => "等待索引释放磁盘",
        BatchState::Quota => "达到缓存上限",
        BatchState::Full => "磁盘空间不足",
        BatchState::Cancelling => "正在取消",
        BatchState::Cancelled => "已取消",
        BatchState::Completed => "已完成",
        BatchState::Failed => "失败",
    };
    format!(
        "{}{} · {state} · {} / {}",
        job.label,
        if job.permanent { " · 长期库" } else { "" },
        job.saved + job.promoted + job.skipped + job.unsupported + job.failed,
        job.total
            .map(|n| n.to_string())
            .unwrap_or_else(|| "正在计数".into())
    )
}

impl Desktop {
    pub(super) fn refresh_image_backgrounds(&self) {
        let size = self.images.size.get();
        self.set_images(0);
        self.set_images(size);
        if let Some(raster) = self.images.preview_raster.borrow().as_ref()
            && let Ok(picture) = bitmap(raster, 232, self.theme.borrow().palette.content_bg)
        {
            self.display_picture(picture);
        }
    }

    pub(super) fn visual_paths(&self) -> Paths {
        self.paths()
    }
    pub(super) fn reset_visual_cache_view(&self) {
        self.images.preview_key.set(None);
        self.images.preview_identity.borrow_mut().take();
        self.set_images(0);
        self.present(true);
    }
    fn paths(&self) -> Paths {
        Paths::new(
            self.config_path
                .borrow()
                .parent()
                .expect("configured preferences folder"),
            &self.local_path,
        )
    }
    pub(super) fn grid_metrics(&self) -> Option<(usize, usize, usize, usize)> {
        if self.images.size.get() <= 18 {
            return None;
        }
        // In icon view the top index is always zero and cache hints may cover
        // just one repainted item. Use the actual grid, including partial rows.
        let mut client = RECT::default();
        let mut origin = POINT::default();
        // SAFETY: The list belongs to this thread and both outputs live through the calls.
        let _ = unsafe { GetClientRect(self.list, &mut client) };
        send(self.list, LVM_GETORIGIN, 0, (&raw mut origin) as isize);
        let spacing = send(self.list, LVM_GETITEMSPACING, 0, 0) as u32;
        let width = (spacing & 0xffff).max(1) as usize;
        let height = (spacing >> 16).max(1) as usize;
        let columns = (client.right as usize / width).max(1);
        let offset = origin.y.max(0) as usize;
        Some((columns, height, offset, client.bottom as usize))
    }
    pub(super) fn visible_range(&self) -> (usize, usize) {
        if let Some((columns, height, offset, viewport)) = self.grid_metrics() {
            let first = offset / height * columns;
            let end = (offset + viewport).div_ceil(height) * columns;
            return (first, end.max(first + 1));
        }
        let top = send(self.list, LVM_GETTOPINDEX, 0, 0).max(0) as usize;
        (
            top,
            top + (send(self.list, LVM_GETCOUNTPERPAGE, 0, 0).max(1) as usize).min(192),
        )
    }
    fn image_id(&self, prefix: &str) -> String {
        let next = self.images.sequence.get().wrapping_add(1);
        self.images.sequence.set(next);
        format!("native-{prefix}-{next}")
    }
    pub(super) fn set_images(&self, size: i32) {
        let pixel_size = theme::scale_px(size, self.theme.borrow().dpi);
        let reset = self.images.size.get() != size || self.images.pixel_size.get() != pixel_size;
        if !reset {
            return;
        }
        // SAFETY: The UI owns this resource, and releases the previous one after detaching it.
        let next = unsafe {
            if size == 0 {
                HIMAGELIST::default()
            } else {
                ImageList_Create(pixel_size, pixel_size, ILC_COLOR32, 16, 16)
            }
        };
        send(
            self.list,
            LVM_SETIMAGELIST,
            LVSIL_SMALL as usize,
            if size == 18 { next.0 } else { 0 },
        );
        send(
            self.list,
            LVM_SETIMAGELIST,
            LVSIL_NORMAL as usize,
            if size > 18 { next.0 } else { 0 },
        );
        let previous = self.images.list.replace(next);
        if !previous.is_invalid() {
            // SAFETY: No control retains the previous image list.
            let _ = unsafe { ImageList_Destroy(Some(previous)) };
        }
        self.images.size.set(size);
        self.images.pixel_size.set(pixel_size);
        self.images
            .generation
            .set(self.images.generation.get().wrapping_add(1));
        self.images.free_slots.borrow_mut().clear();
        self.images.entry_icons.borrow_mut().clear();
        for (_, request) in self.images.pending.borrow_mut().drain() {
            visuals::cancel(&self.visuals, &request);
        }
        self.images.pending_types.borrow_mut().clear();
        self.images.type_icons.borrow_mut().clear();
        self.images.dirty.borrow_mut().clear();
        if !next.is_invalid() {
            // SAFETY: The standard icon is shared and copied into the owned list.
            unsafe {
                if let Ok(icon) = LoadIconW(None, IDI_APPLICATION) {
                    ImageList_ReplaceIcon(next, -1, icon);
                }
            }
        }
    }
    pub(super) fn row_image(&self, row: usize) -> i32 {
        if self.images.size.get() == 0 {
            return -1;
        }
        let Some(record) = self.record(row) else {
            return 0;
        };
        let ext = type_key(&record.row.name, record.row.kind == "folder");
        if needs_file_image(&ext, record.online, self.images.size.get() > 18)
            && let Some(&index) = self.images.entry_icons.borrow().get(&entry_key(&record))
            && index > 0
        {
            return index;
        }
        self.images
            .type_icons
            .borrow()
            .get(&ext)
            .copied()
            .unwrap_or(0)
    }
    pub(super) fn queue_images(&self) {
        if self.images.size.get() == 0 || self.images.queued.replace(true) {
            return;
        }
        // SAFETY: This is a value-only wakeup for our own window.
        if unsafe { PostMessageW(Some(self.hwnd), LOAD_IMAGES, WPARAM(0), LPARAM(0)) }.is_err() {
            self.images.queued.set(false);
        }
    }
    fn add_raster(&self, image: Option<Raster>) -> i32 {
        let background = self.theme.borrow().palette.content_bg;
        let Some(bm) =
            image.and_then(|r| bitmap(&r, self.images.pixel_size.get(), background).ok())
        else {
            return 0;
        };
        // SAFETY: Both image list operations copy the bitmap before we release it.
        let index = unsafe {
            let list = self.images.list.get();
            let index = if let Some(slot) = self.images.free_slots.borrow_mut().pop() {
                if ImageList_Replace(list, slot, bm, None).as_bool() {
                    slot
                } else {
                    0
                }
            } else {
                ImageList_Add(list, bm, None)
            };
            let _ = DeleteObject(bm.into());
            index.max(0)
        };
        if index > 0 {
            self.images.dirty.borrow_mut().insert(index);
        }
        index
    }
    pub(super) fn images_tick(&self) {
        let status = batch::status(&self.visuals);
        if status.as_ref().is_none_or(|job| job.state.finished())
            && self
                .images
                .idle_check
                .get()
                .is_none_or(|t| t.elapsed().as_secs() >= 60)
        {
            self.images.idle_check.set(Some(std::time::Instant::now()));
            let visuals = self.visuals.clone();
            self.spawn(
                async move { visuals::library::compact_idle(&visuals).await },
                |app, result| {
                    if let Err(e) = result {
                        app.status(&format!("长期库整理未完成，{e}"))
                    }
                },
            );
        }
        let next = status
            .as_ref()
            .filter(|job| !job.state.finished())
            .map(batch_status)
            .unwrap_or_default();
        if *self.images.batch_line.borrow() != next {
            let was_active = !self.images.batch_line.borrow().is_empty();
            *self.images.batch_line.borrow_mut() = next.clone();
            if next.is_empty()
                && was_active
                && let Some(job) = &status
            {
                self.set_images(0);
                self.images.preview_key.set(None);
                self.present(true);
                self.status(&batch_status(job));
                self.refresh_status_right();
            } else if !next.is_empty() {
                self.set_status_right(&next);
            } else {
                self.refresh_status_right();
            }
        }
        self.queue_images();
    }
    pub(super) fn load_images(&self) {
        self.images.queued.set(false);
        let size = self.images.size.get();
        if size == 0 || self.images.list.get().is_invalid() {
            return;
        }
        let (start, end) = self.visible_range();
        let end = end.min(send(self.list, LVM_GETITEMCOUNT, 0, 0).max(0) as usize);
        let dirty = self.images.dirty.take();
        if !dirty.is_empty() {
            let mut first = None;
            for pos in start..=end {
                if pos < end && dirty.contains(&self.row_image(pos)) {
                    first.get_or_insert(pos);
                } else if let Some(from) = first.take() {
                    send(self.list, LVM_REDRAWITEMS, from, (pos - 1) as isize);
                }
            }
        }
        let mut types: HashMap<String, usize> = HashMap::new();
        let mut records = Vec::new();
        for pos in start..end {
            let Some(record) = self.record(pos) else {
                continue;
            };
            let ext = type_key(&record.row.name, record.row.kind == "folder");
            let specific = needs_file_image(&ext, record.online, size > 18);
            *types.entry(ext).or_default() += 1;
            if specific {
                let key = PendingKey {
                    position: pos,
                    filesystem: record.reference.filesystem_id.clone(),
                    generation: record.reference.generation.clone(),
                    entry: record.reference.entry.clone(),
                };
                records.push((key, record));
            }
        }
        if self.images.type_icons.borrow().len() >= 256 {
            self.images.type_icons.borrow_mut().retain(|ext, index| {
                if types.contains_key(ext) {
                    return true;
                }
                if *index > 0 {
                    self.images.free_slots.borrow_mut().push(*index);
                }
                false
            });
        }
        if self.images.entry_icons.borrow().len() >= 384 {
            let visible = records
                .iter()
                .map(|(_, r)| entry_key(r))
                .collect::<HashSet<_>>();
            self.images.entry_icons.borrow_mut().retain(|key, index| {
                if visible.contains(key) {
                    return true;
                }
                if *index > 0 {
                    self.images.free_slots.borrow_mut().push(*index);
                }
                false
            });
        }
        self.images.pending.borrow_mut().retain(|pending, id| {
            if records.iter().any(|(key, _)| key == pending) {
                return true;
            }
            visuals::cancel(&self.visuals, id);
            false
        });
        let mut available = 6usize.saturating_sub(
            self.images.pending.borrow().len() + self.images.pending_types.borrow().len(),
        );
        let generation = self.images.generation.get();
        let pixels = self.images.pixel_size.get() as u32;
        let mut types = types.into_iter().collect::<Vec<_>>();
        types.sort_unstable_by_key(|(_, count)| std::cmp::Reverse(*count));
        for (ext, _) in types {
            if available == 0 {
                break;
            }
            if self.images.type_icons.borrow().contains_key(&ext)
                || !self.images.pending_types.borrow_mut().insert(ext.clone())
            {
                continue;
            }
            available -= 1;
            let visuals = self.visuals.clone();
            let folder = ext == "/";
            let name = if folder || ext.is_empty() {
                "file".into()
            } else {
                format!("file.{ext}")
            };
            self.spawn(
                async move {
                    let image = visuals::type_icon(&visuals, name, folder, pixels.min(256))
                        .await
                        .ok()?;
                    raster(&image).ok().flatten()
                },
                move |app, raster| {
                    if generation != app.images.generation.get() {
                        return;
                    }
                    app.images.pending_types.borrow_mut().remove(&ext);
                    let index = app.add_raster(raster);
                    app.images.type_icons.borrow_mut().insert(ext, index);
                    app.queue_images();
                },
            );
        }
        for (key, record) in records {
            if available == 0 {
                break;
            }
            let ekey = entry_key(&record);
            if self.images.entry_icons.borrow().contains_key(&ekey)
                || self.images.pending.borrow().contains_key(&key)
            {
                continue;
            }
            available -= 1;
            let request = self.image_id("row");
            self.images
                .pending
                .borrow_mut()
                .insert(key.clone(), request.clone());
            let visuals = self.visuals.clone();
            let paths = self.paths();
            let kind = if size > 18 && record.row.kind != "folder" {
                Kind::Thumbnail
            } else {
                Kind::Icon
            };
            let limit = if matches!(kind, Kind::Icon) {
                256
            } else {
                1024
            };
            let id = request.clone();
            self.spawn(
                async move {
                    let image = visuals::preview(
                        &visuals,
                        paths,
                        request,
                        (record.reference, record.row),
                        kind,
                        pixels.min(limit),
                        Arc::new(|_| {}),
                    )
                    .await
                    .ok()?;
                    raster(&image).ok().flatten()
                },
                move |app, raster| {
                    if generation != app.images.generation.get()
                        || app.images.pending.borrow().get(&key) != Some(&id)
                    {
                        return;
                    }
                    app.images.pending.borrow_mut().remove(&key);
                    app.queue_images();
                    if app.images.entry_icons.borrow().contains_key(&ekey)
                        || app
                            .record(key.position)
                            .is_none_or(|r| entry_key(&r) != ekey)
                    {
                        return;
                    }
                    let index = app.add_raster(raster);
                    app.images.entry_icons.borrow_mut().insert(ekey, index);
                },
            );
        }
    }
    pub(super) fn current_preview_bitmap(&self) -> HBITMAP {
        self.images.bitmap.get()
    }
    fn display_picture(&self, picture: HBITMAP) {
        if picture.is_invalid() {
            self.images.preview_raster.borrow_mut().take();
        }
        let previous = self.images.bitmap.replace(picture);
        if !previous.is_invalid() {
            // SAFETY: The inspector reads `self.images.bitmap` synchronously on the UI thread.
            let _ = unsafe { DeleteObject(previous.into()) };
        }
        chrome::invalidate(self.preview);
    }
    pub(super) fn update_preview(&self) {
        let (home, tasks, enabled, tab, epoch) = {
            let tabs = self.tabs.borrow();
            let tab = tabs.active();
            (
                matches!(tab.pane, Page::Overview),
                matches!(tab.pane, Page::Tasks),
                tab.preview && matches!(tab.pane, Page::Browse(_) | Page::Search(_)),
                tab.id,
                tab.epoch,
            )
        };
        if home || tasks {
            self.images.preview_key.set(None);
            if let Some(request) = self.images.preview_request.take() {
                visuals::cancel(&self.visuals, &request);
            }
            self.images.preview_identity.borrow_mut().take();
            if !self.images.bitmap.get().is_invalid() {
                self.display_picture(HBITMAP::default());
            }
            self.set_inspector(if tasks {
                self.task_inspector_model()
            } else {
                self.asset_inspector_model()
            });
            return;
        }
        let selected = enabled.then(|| self.single()).flatten();
        let key = selected.map(|i| (tab, epoch, i));
        let record = enabled
            .then(|| selected.and_then(|i| self.record(i)))
            .flatten();
        let next_identity = record.as_ref().map(|r| {
            (
                entry_key(r),
                r.connection.clone(),
                r.partial,
                r.indexed_at,
                r.needs_validation,
            )
        });
        if key.is_some()
            && key == self.images.preview_key.get()
            && *self.images.preview_identity.borrow() == next_identity
        {
            return;
        }
        let keep_picture = self.images.preview_key.get().is_some()
            && !self.images.bitmap.get().is_invalid()
            && self
                .images
                .preview_identity
                .borrow()
                .as_ref()
                .zip(next_identity.as_ref())
                .is_some_and(|(old, new)| old.0 == new.0);
        if let Some(request) = self.images.preview_request.take() {
            visuals::cancel(&self.visuals, &request);
        }
        self.images.preview_key.set(None);
        *self.images.preview_identity.borrow_mut() = next_identity;
        if !keep_picture && !self.images.bitmap.get().is_invalid() {
            self.display_picture(HBITMAP::default());
        }
        if !enabled {
            return;
        }
        let Some(record) = record else {
            let count = send(self.list, LVM_GETSELECTEDCOUNT, 0, 0);
            let model = if count > 1 {
                inspector::InspectorModel {
                    title: format!("已选择 {count} 项"),
                    subtitle: Some("支持批量复制、导出或拖出到资源管理器".into()),
                    badge: Some(("多选".into(), inspector::BadgeTone::Accent)),
                    ..Default::default()
                }
            } else if count == 1 {
                inspector::InspectorModel {
                    title: "正在读取文件详情…".into(),
                    ..Default::default()
                }
            } else {
                inspector::InspectorModel {
                    title: "文件详情与预览".into(),
                    subtitle: Some("选择任意文件或文件夹查看元数据和缩略图".into()),
                    ..Default::default()
                }
            };
            self.set_inspector(model);
            return;
        };
        let state_label = files::choice_label(&record.connection);
        let state_tone = match record.connection.as_str() {
            "online" => inspector::BadgeTone::Success,
            "offline" => inspector::BadgeTone::Muted,
            _ => inspector::BadgeTone::Warning,
        };
        let is_folder = record.row.kind == "folder";
        let mut warnings = vec![];
        if record.partial {
            warnings.push("此目录仅有部分索引，可能缺少未扫描的子项。".into());
        }
        if record.needs_validation {
            warnings.push("索引待校验，结果可能与磁盘现状不同。".into());
        }
        let disk = self
            .snapshot
            .borrow()
            .assets
            .iter()
            .map(|a| &a.registration)
            .find(|r| {
                r.partition_id == record.source.id && r.filesystem_id == record.source.filesystem
            })
            .map(|r| {
                library::disk_label(
                    r.observation.model.as_deref(),
                    r.observation.disk_bytes,
                    &r.disk_id,
                )
            })
            .unwrap_or_else(|| "未确认".into());
        let mut actions = vec![];
        if record.online {
            actions.push(inspector::InspectorAction {
                command_id: files::OPEN,
                label: "打开",
                enabled: true,
            });
            actions.push(inspector::InspectorAction {
                command_id: files::LOCATE,
                label: "定位",
                enabled: true,
            });
            if !is_folder {
                actions.push(inspector::InspectorAction {
                    command_id: REBUILD_THUMBNAIL,
                    label: "补建缩略图",
                    enabled: true,
                });
            } else {
                actions.push(inspector::InspectorAction {
                    command_id: files::COPY_PATH,
                    label: "复制路径",
                    enabled: true,
                });
            }
        } else {
            actions.push(inspector::InspectorAction {
                command_id: files::COPY_PATH,
                label: "复制路径",
                enabled: true,
            });
        }
        let base_model = inspector::InspectorModel {
            title: record.row.name.clone(),
            subtitle: Some(if is_folder {
                "文件夹".into()
            } else {
                files::format_file_size(record.row.size.as_deref())
            }),
            badge: Some((
                format!("{} · {state_label}", record.source.name),
                state_tone,
            )),
            capacity: None,
            thumbnail_caption: if keep_picture {
                self.inspector_state
                    .model
                    .borrow()
                    .thumbnail_caption
                    .clone()
            } else {
                (!is_folder).then(|| "正在读取缩略图…".into())
            },
            fields: vec![
                ("物理硬盘".into(), disk),
                (
                    if record.online {
                        "索引时间"
                    } else {
                        "上次快照"
                    }
                    .into(),
                    library::date(record.indexed_at),
                ),
                ("分区内路径".into(), record.row.path.clone()),
                (
                    "修改时间".into(),
                    files::file_date(record.row.modified.as_deref()),
                ),
                (
                    "创建时间".into(),
                    files::file_date(record.row.created.as_deref()),
                ),
            ],
            warnings,
            copy_path: Some(record.row.path.clone()),
            actions,
        };
        self.set_inspector(base_model.clone());
        self.images.preview_key.set(key);
        if is_folder || keep_picture {
            return;
        }
        let request = self.image_id("preview");
        self.images.preview_request.replace(Some(request.clone()));
        let paths = self.paths();
        let visuals = self.visuals.clone();
        self.spawn(
            async move {
                let image = visuals::preview(
                    &visuals,
                    paths,
                    request,
                    (record.reference, record.row),
                    Kind::Thumbnail,
                    256,
                    Arc::new(|_| {}),
                )
                .await
                .map_err(anyhow::Error::msg)?;
                let raster = raster(&image)?;
                Ok::<_, anyhow::Error>((image, raster))
            },
            move |app, result| {
                if key != app.images.preview_key.get() {
                    return;
                }
                app.images.preview_request.take();
                let mut model = base_model;
                match result {
                    Ok((image, Some(raster))) => {
                        match bitmap(&raster, 232, app.theme.borrow().palette.content_bg) {
                            Ok(bm) => {
                                app.images.preview_raster.replace(Some(raster));
                                app.display_picture(bm);
                            }
                            Err(e) => {
                                model.thumbnail_caption = Some(format!("缩略图无法显示：{e:#}"));
                                app.set_inspector(model);
                                return;
                            }
                        }
                        let state = if image.historical {
                            "缓存缩略图（历史）"
                        } else if image.source == "local_cache" {
                            "缓存缩略图"
                        } else {
                            "系统缩略图"
                        };
                        model.thumbnail_caption = Some(format!(
                            "{state}{}",
                            image.warning.map_or(String::new(), |w| format!(" · {w}"))
                        ));
                    }
                    Ok((image, None)) => {
                        model.thumbnail_caption = Some(
                            if image.historical {
                                "离线，暂无缓存缩略图"
                            } else {
                                "此格式暂无缩略图"
                            }
                            .into(),
                        );
                    }
                    Err(e) => {
                        model.thumbnail_caption = Some(format!("缩略图读取失败：{e:#}"));
                    }
                }
                app.set_inspector(model);
            },
        );
    }

    pub(super) fn keep_thumbnail(&self) {
        let Some(record) = self
            .single()
            .and_then(|i| self.record(i))
            .filter(|r| r.row.kind != "folder")
        else {
            return;
        };
        let visuals = self.visuals.clone();
        let paths = self.paths();
        self.spawn(
            async move { visuals::library::promote(&visuals, paths, record.reference).await },
            |app, res| match res {
                Ok(()) => app.status("已长期保留此缩略图"),
                Err(e) => info(app.hwnd, "无法长期保留", &e),
            },
        );
    }
    pub(super) fn rebuild_thumbnail(&self) {
        let Some(record) = self
            .single()
            .and_then(|i| self.record(i))
            .filter(|r| r.online && r.row.kind != "folder")
        else {
            return;
        };
        let visuals = self.visuals.clone();
        let paths = self.paths();
        let permanent = if paths.library_settings().is_ok_and(|s| s.enabled) {
            let Some(mut form) = self.ask(
                "补建缩略图 · 将替换所选区的同版本图",
                &[Field::Choice(
                    "保存到",
                    vec!["临时浏览缓存".into(), "长期离线缩略图库".into()],
                    0,
                )],
            ) else {
                return;
            };
            form.choice() == 1
        } else {
            false
        };
        let request = self.image_id("ffmpeg");
        self.status("正在用 FFmpeg 补建缩略图…");
        self.spawn(
            async move {
                visuals::ffmpeg::rebuild(&visuals, paths, request, record.reference, permanent)
                    .await
            },
            |app, result| match result {
                Ok(()) => {
                    app.images.preview_key.set(None);
                    app.set_images(0);
                    app.present(true);
                    app.status("已补建缩略图");
                }
                Err(e) => info(app.hwnd, "缩略图补建失败", &e),
            },
        );
    }
    pub(super) fn analyze_files(
        &self,
        selected: Option<stashfinder_core::assets::Asset>,
        folder: Option<stashfinder_core::file_operations::EntryRef>,
    ) {
        let mounted = self
            .snapshot
            .borrow()
            .assets
            .iter()
            .filter(|a| a.registration.state == "ready")
            .cloned()
            .collect::<Vec<_>>();
        if mounted.is_empty() {
            info(self.hwnd, "分析文件", "尚无已登记分区。");
            return;
        }
        let selected_index = selected
            .as_ref()
            .and_then(|s| {
                mounted
                    .iter()
                    .position(|a| a.registration.partition_id == s.registration.partition_id)
            })
            .unwrap_or(0);
        let mut fields = vec![
            Field::Choice(
                "分区",
                mounted
                    .iter()
                    .map(|r| r.registration.name.clone())
                    .collect(),
                selected_index,
            ),
            Field::Check("预生成缩略图", true),
            Field::Check("分析视频容器（ffprobe）", false),
            Field::Choice("已有结果", vec!["跳过已有".into(), "全部重建".into()], 0),
        ];
        if folder.is_some() {
            fields.push(Field::Check("仅当前目录", true));
        }
        let enabled = self.paths().library_settings().is_ok_and(|s| s.enabled);
        if enabled {
            fields.push(Field::Choice(
                "缩略图保存到",
                vec!["临时浏览缓存".into(), "长期离线缩略图库".into()],
                0,
            ));
        }
        let Some(mut form) = self.ask("分析文件", &fields) else {
            return;
        };
        let r = &mounted[form.choice()].registration;
        let thumbnails = form.check();
        let analyse = form.check();
        let rebuild = form.choice() == 1;
        let use_folder = folder.is_some() && form.check();
        let scoped = folder.filter(|f| {
            use_folder && f.partition_id == r.partition_id && f.filesystem_id == r.filesystem_id
        });
        if use_folder && scoped.is_none() {
            info(self.hwnd, "分析文件", "当前目录属于另一个分区。");
            return;
        }
        if !analyse && !thumbnails {
            info(self.hwnd, "分析文件", "请选择一项操作。");
            return;
        }
        let permanent = enabled && thumbnails && form.choice() == 1;
        let options = BatchOptions {
            permanent,
            partition_id: r.partition_id.clone(),
            filesystem_id: r.filesystem_id.clone(),
            label: r.name.clone(),
            folder: scoped.as_ref().map(|f| f.entry.clone()),
            generation: scoped.as_ref().map(|f| f.generation.clone()),
            rebuild,
            analyse,
            thumbnails,
        };
        if !permanent {
            self.start_analysis(options);
            return;
        }
        let label = options.label.clone();
        let paths = self.paths();
        let visuals = self.visuals.clone();
        self.spawn(async move{
            let status=visuals::library::status(&visuals,paths).await?;
            let scope=if let Some(reference)=scoped{
                let Response::VisualRecord(row)=crate::runtime::request(Action::FileInspect(reference)).await.map_err(|e|e.to_string())? else{return Err("无法核实目录，请刷新后重选".to_owned())};
                format!("{}（含子目录）",String::from_utf16_lossy(&row.target.file.relative))
            }else{"整个分区".to_string()};
            let available=library::bytes(status.settings.limit.saturating_sub(status.stats.used).max(0) as u64);
            let free=status.free.map(library::bytes).unwrap_or_else(||"未知".into());
            Ok(format!("{} · {scope}\r\n可用额度 {available} · 磁盘剩余 {free}\r\n大小取决于生成结果，达到上限后暂停。继续？",label))
        },move |app,result|match result {
            Ok(message)=>if confirm(app.hwnd,"长期保存缩略图",&message){app.start_analysis(options);},
            Err(e)=>info(app.hwnd,"无法确认保存范围",&e)
        });
    }
    fn start_analysis(&self, options: BatchOptions) {
        let paths = self.paths();
        let visuals = self.visuals.clone();
        self.spawn(
            async move { batch::start(&visuals, paths, options, || {}).await },
            |app, result| match result {
                Ok(()) => {
                    app.open_tab(Page::Tasks);
                    app.status("已启动文件分析任务");
                }
                Err(e) => info(app.hwnd, "任务启动失败", &e),
            },
        );
    }
    pub(super) fn batch_progress(&self) {
        modals::open_batch_progress_modal(self);
    }
}
