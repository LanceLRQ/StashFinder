use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use stashfinder_core::search::{
    FILE_TYPES, FileFilter, Query, QueryOptions, builtin_type, normalize_extensions,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    Overview,
    Files,
    Tasks,
    Settings,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileView {
    #[default]
    Details,
    Small,
    Medium,
    Large,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    #[serde(default = "default_categories")]
    pub categories: Vec<Category>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filter_presets: Vec<FilterPreset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub search_bookmarks: Vec<SearchBookmark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browse_filter: Option<String>,
    pub version: u32,
    pub collapsed: bool,
    pub start_page: Page,
    pub include_path: bool,
    #[serde(default)]
    pub search_online_only: bool,
    #[serde(default)]
    pub search_include_history: bool,
    #[serde(default)]
    pub default_view: FileView,
    #[serde(default)]
    pub default_preview: bool,
    #[serde(default)]
    pub restore_tabs: bool,
    #[serde(default = "default_true")]
    pub show_status_bar: bool,
    #[serde(default = "default_true")]
    pub show_filter_bar: bool,
    #[serde(default = "default_true")]
    pub native_context_menu: bool,
    #[serde(default)]
    pub theme: ThemeMode,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: 1,
            collapsed: false,
            start_page: Page::Overview,
            include_path: true,
            search_online_only: false,
            search_include_history: false,
            default_view: FileView::Details,
            default_preview: false,
            restore_tabs: false,
            show_status_bar: true,
            show_filter_bar: true,
            native_context_menu: true,
            theme: ThemeMode::System,
            categories: default_categories(),
            filter_presets: Vec::new(),
            search_bookmarks: Vec::new(),
            browse_filter: None,
        }
    }
}
fn default_true() -> bool {
    true
}

pub fn profile_path(config: &Path, root: &Path) -> PathBuf {
    match stashfinder_service::library::profile_id(root) {
        Some(id) => config.join(format!("preferences-{id}.json")),
        None => config.join("preferences.json"),
    }
}

pub fn initialize_profile(config: &Path, root: &Path, seed: Option<&str>) -> Result<PathBuf> {
    let path = profile_path(config, root);
    if let Some(seed) = seed
        && !path.try_exists()?
    {
        write(&path, &serde_json::from_str(seed)?)?;
    }
    Ok(path)
}

pub fn read(path: &Path) -> Result<Preferences> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Preferences::default()),
        Err(e) => return Err(e).with_context(|| format!("无法读取设置：{}", path.display())),
    };
    let mut preferences: Preferences = serde_json::from_slice(&bytes)
        .with_context(|| format!("设置格式损坏，请备份后移走该文件再重启：{}", path.display()))?;
    ensure!(
        preferences.version == 1,
        "设置版本不受支持，请使用匹配的应用版本"
    );
    normalize(&mut preferences)?;
    // Upgrade only the complete, untouched set shipped before the expanded file types.
    let original = [
        ("视频", "mp4,mkv,avi,mov,wmv,webm,ts,m2ts"),
        ("图片", "jpg,jpeg,png,gif,webp,bmp,tif,tiff,heic,svg"),
        ("音频", "mp3,flac,wav,aac,ogg,m4a,ape"),
        ("文档", "pdf,doc,docx,xls,xlsx,ppt,pptx,txt,md,epub"),
        ("压缩包", "zip,rar,7z,tar,gz,bz2,xz"),
        ("程序", "exe,msi,dll,bat,cmd,ps1"),
    ];
    if preferences.categories.len() == original.len()
        && preferences
            .categories
            .iter()
            .zip(original)
            .all(|(category, (name, extensions))| {
                category.name == name
                    && category
                        .extensions
                        .iter()
                        .map(String::as_str)
                        .eq(extensions.split(','))
            })
    {
        preferences.categories = default_categories();
    }
    Ok(preferences)
}

pub fn write(path: &Path, preferences: &Preferences) -> Result<()> {
    let mut preferences = preferences.clone();
    normalize(&mut preferences)?;
    ensure!(preferences.version == 1, "设置版本不受支持");
    read(path)?;
    let parent = path.parent().context("设置路径缺少父目录")?;
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&serde_json::to_vec_pretty(&preferences)?)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(path)
        .map_err(|e| e.error)
        .with_context(|| format!("未能替换设置文件，原设置保留：{}", path.display()))?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Category {
    pub name: String,
    pub extensions: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterPreset {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub keyword: String,
    pub id: String,
    pub name: String,
    pub rule: FileFilter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchBookmark {
    pub id: String,
    pub name: String,
    pub query: BookmarkedSearch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookmarkedSearch {
    pub text: String,
    pub names_only: bool,
    pub options: QueryOptions,
    pub scope: Option<BookmarkScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookmarkScope {
    pub partition_id: String,
    pub filesystem_id: String,
    pub entry: Option<Vec<u8>>,
}
fn default_categories() -> Vec<Category> {
    FILE_TYPES
        .iter()
        .map(|(name, _, ext)| Category {
            name: (*name).into(),
            extensions: ext.split(',').map(String::from).collect(),
        })
        .collect()
}

pub fn check_keyword(keyword: &str, presets: &[FilterPreset], current: Option<&str>) -> Result<()> {
    if keyword.is_empty() {
        return Ok(());
    }
    ensure!(
        (2..=32).contains(&keyword.chars().count())
            && keyword.chars().all(|c| c.is_alphanumeric() || c == '_'),
        "宏名称须为 2 到 32 个字母、汉字、数字或下划线，不含冒号"
    );
    ensure!(
        builtin_type(keyword).is_none()
            && !matches!(
                keyword,
                "file"
                    | "folder"
                    | "ext"
                    | "size"
                    | "dm"
                    | "dc"
                    | "dupe"
                    | "dupesize"
                    | "sizedupe"
                    | "regex"
                    | "path"
                    | "name"
                    | "parent"
                    | "ancestor"
            ),
        "宏名称与内置搜索指令重复"
    );
    ensure!(
        !presets
            .iter()
            .any(|p| Some(p.id.as_str()) != current && p.keyword.eq_ignore_ascii_case(keyword)),
        "该宏已被其他筛选器使用"
    );
    Ok(())
}
fn normalize(p: &mut Preferences) -> Result<()> {
    ensure!(p.categories.len() <= 32, "文件分类最多 32 个");
    let mut names = std::collections::HashSet::new();
    for c in &mut p.categories {
        c.name = c.name.trim().into();
        ensure!(
            !c.name.is_empty()
                && c.name.len() <= 256
                && !c.name.chars().any(char::is_control)
                && names.insert(c.name.to_lowercase()),
            "分类名称无效或重复"
        );
        ensure!(
            !c.extensions.is_empty() && c.extensions.len() <= 256,
            "分类扩展名数量无效"
        );
        c.extensions = normalize_extensions(&c.extensions)?;
    }
    ensure!(p.filter_presets.len() <= 64, "最多保存 64 个筛选预设");
    names.clear();
    let mut ids = std::collections::HashSet::new();
    for preset in &mut p.filter_presets {
        preset.keyword = preset.keyword.trim().to_ascii_lowercase();
        preset.rule.expression = preset.rule.expression.trim().to_owned();
    }
    for preset in &p.filter_presets {
        check_keyword(&preset.keyword, &p.filter_presets, Some(&preset.id))?;
    }
    for preset in &mut p.filter_presets {
        ensure!(
            preset
                .id
                .strip_prefix("user:")
                .is_some_and(|id| !id.is_empty()
                    && id.len() <= 64
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                && ids.insert(preset.id.as_str()),
            "筛选预设标识无效或重复"
        );
        preset.name = preset.name.trim().into();
        ensure!(
            !preset.name.is_empty()
                && preset.name.len() <= 256
                && !preset.name.chars().any(char::is_control)
                && names.insert(preset.name.to_lowercase()),
            "筛选预设名称无效或重复"
        );
        preset.rule.extensions = normalize_extensions(&preset.rule.extensions)?;
        preset.rule.video_extensions = normalize_extensions(&preset.rule.video_extensions)?;
        preset.rule.compile()?;
    }
    if p.browse_filter.as_deref().is_some_and(|id| {
        id != "@folder"
            && !ids.contains(id)
            && !id
                .strip_prefix("category:")
                .is_some_and(|name| p.categories.iter().any(|c| c.name == name))
    }) {
        p.browse_filter = None;
    }
    ensure!(p.search_bookmarks.len() <= 64, "最多保存 64 个搜索书签");
    names.clear();
    ids.clear();
    for bookmark in &mut p.search_bookmarks {
        ensure!(
            !bookmark.id.is_empty()
                && bookmark.id.len() <= 64
                && bookmark
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && ids.insert(bookmark.id.as_str()),
            "书签标识无效或重复"
        );
        bookmark.name = bookmark.name.trim().into();
        ensure!(
            !bookmark.name.is_empty()
                && bookmark.name.len() <= 256
                && !bookmark.name.chars().any(char::is_control)
                && names.insert(bookmark.name.to_lowercase()),
            "书签名称无效或重复"
        );
        let query = &bookmark.query;
        ensure!(
            query.options.scope.is_none(),
            "书签目录范围缺少文件系统标识"
        );
        if let Some(scope) = &query.scope {
            ensure!(
                [&scope.partition_id, &scope.filesystem_id]
                    .into_iter()
                    .all(|id| {
                        !id.is_empty()
                            && id.len() <= 64
                            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    && scope
                        .entry
                        .as_ref()
                        .is_none_or(|entry| !entry.is_empty() && entry.len() <= 65_534),
                "书签搜索范围无效"
            );
        }
        Query::compile(&query.text, query.names_only, &query.options)
            .with_context(|| format!("书签「{}」的搜索条件无效", bookmark.name))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unedited_legacy_categories_receive_new_extensions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let mut prefs = Preferences::default();
        for (cat, n) in prefs.categories.iter_mut().zip([8, 10, 7, 10, 7, 6]) {
            cat.extensions.truncate(n);
        }
        std::fs::write(&path, serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(read(&path).unwrap().categories, default_categories());
        prefs.categories[1].extensions.push("custom".into());
        std::fs::write(&path, serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(read(&path).unwrap().categories, prefs.categories);
    }

    #[test]
    fn filter_macros_are_unique_and_preserve_custom_categories() {
        let mut raw = serde_json::to_value(Preferences::default()).unwrap();
        raw["categories"] = serde_json::json!([{"name":"图片","extensions":["abc"]}]);
        raw["filter_presets"] = serde_json::json!([{"id":"user:p","name":"大图","keyword":"Big","rule":{"expression":"ext:jpg size:>1mb"}}]);
        let mut prefs: Preferences = serde_json::from_value(raw.clone()).unwrap();
        normalize(&mut prefs).unwrap();
        assert_eq!(prefs.categories[0].extensions, ["abc"]);
        assert_eq!(
            serde_json::to_value(&prefs).unwrap()["filter_presets"][0]["keyword"],
            "big"
        );
        for keyword in ["PIC", "ext", "video:", "not valid", "d"] {
            raw["filter_presets"][0]["keyword"] = serde_json::json!(keyword);
            let mut invalid: Preferences = serde_json::from_value(raw.clone()).unwrap();
            assert!(normalize(&mut invalid).is_err(), "{keyword}");
        }
    }

    #[test]
    fn bookmarks_round_trip_query_and_scope_and_reject_invalid_updates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let mut json = serde_json::json!({"version":1,"collapsed":false,"start_page":"overview","include_path":true});
        std::fs::write(&path, json.to_string()).unwrap();
        assert!(read(&path).unwrap().search_bookmarks.is_empty());
        json["search_bookmarks"] = serde_json::json!([{
            "id":"a-1", "name":" 离线文档 ", "query": {
                "text":"report", "names_only":true,
                "options":{"case_sensitive":true,"mode":"whole_word","extensions":["pdf"],"sort":"size","descending":true,"include_history":true},
                "scope":{"partition_id":"p","filesystem_id":"fs","entry":[1,2]}
            }
        }]);
        write(&path, &serde_json::from_value(json.clone()).unwrap()).unwrap();
        let saved = read(&path).unwrap();
        let bookmark = &saved.search_bookmarks[0];
        assert_eq!(bookmark.name, "离线文档");
        assert_eq!(
            bookmark.query.scope.as_ref().unwrap().entry,
            Some(vec![1, 2])
        );
        assert_eq!(bookmark.query.options.extensions, ["pdf"]);
        assert!(bookmark.query.options.case_sensitive && bookmark.query.options.descending);
        let mut bad = json.clone();
        bad["search_bookmarks"][0]["query"]["scope"]["filesystem_id"] = "".into();
        assert!(write(&path, &serde_json::from_value(bad).unwrap()).is_err());
        let mut bad = json.clone();
        bad["search_bookmarks"][0]["query"]["text"] = "<".into();
        assert!(write(&path, &serde_json::from_value(bad).unwrap()).is_err());
        let mut bad = json.clone();
        let mut duplicate = bad["search_bookmarks"][0].clone();
        duplicate["id"] = "b-1".into();
        bad["search_bookmarks"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(write(&path, &serde_json::from_value(bad).unwrap()).is_err());
        assert_eq!(read(&path).unwrap(), saved);
    }

    #[test]
    fn legacy_preferences_default_to_all_registered_disks_and_details() {
        let old: Preferences = serde_json::from_str(
            r#"{"version":1,"collapsed":false,"start_page":"overview","include_path":true}"#,
        )
        .unwrap();
        assert!(!old.search_online_only && !old.search_include_history && !old.default_preview);
        assert_eq!(old.default_view, FileView::Details);
        assert_eq!(old.theme, ThemeMode::System);
        assert!(old.show_status_bar);
        assert!(old.native_context_menu);
        assert!(serde_json::from_str::<Preferences>(
            r#"{"version":1,"collapsed":false,"start_page":"overview","include_path":true,"default_view":"invalid"}"#
        ).is_err());
    }
    #[test]
    fn theme_preference_round_trips_all_modes() {
        for (mode, name) in [
            (ThemeMode::System, "system"),
            (ThemeMode::Light, "light"),
            (ThemeMode::Dark, "dark"),
        ] {
            let prefs = Preferences {
                theme: mode,
                ..Default::default()
            };
            let json = serde_json::to_value(&prefs).unwrap();
            assert_eq!(json["theme"], name);
            assert_eq!(serde_json::from_value::<Preferences>(json).unwrap(), prefs);
        }
    }
    #[test]
    fn round_trips_presets_and_clears_a_removed_selection_without_losing_legacy_categories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        std::fs::write(&path, r#"{"version":1,"collapsed":false,"start_page":"overview","include_path":true,"categories":[{"name":"我的图片","extensions":["webp"]}]}"#).unwrap();
        let old = read(&path).unwrap();
        let mut next = serde_json::to_value(&old).unwrap();
        next["filter_presets"] = serde_json::json!([{"id":"user:images","name":"大图","rule":{"extensions":[".WEBP"],"size":{"min":"10"}}}]);
        next["browse_filter"] = serde_json::json!("user:images");
        write(&path, &serde_json::from_value(next).unwrap()).unwrap();
        let mut saved = serde_json::to_value(read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["filter_presets"][0]["rule"]["extensions"],
            serde_json::json!(["webp"])
        );
        assert_eq!(saved["browse_filter"], "user:images");
        assert_eq!(
            saved["categories"],
            serde_json::to_value(old.categories).unwrap()
        );
        saved["filter_presets"] = serde_json::json!([]);
        write(&path, &serde_json::from_value(saved).unwrap()).unwrap();
        let cleared = serde_json::to_value(read(&path).unwrap()).unwrap();
        assert!(cleared["browse_filter"].is_null());
    }
    #[test]
    fn categories_normalize_and_reject_invalid_or_duplicate_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let mut prefs = Preferences {
            categories: vec![Category {
                name: "Custom".into(),
                extensions: vec![".JPG".into(), "jpg".into(), "PNG".into()],
            }],
            ..Default::default()
        };
        write(&path, &prefs).unwrap();
        let saved = read(&path).unwrap();
        assert_eq!(saved.categories[0].extensions, ["jpg", "png"]);
        prefs.categories[0].extensions = vec!["*.jpg".into()];
        assert!(write(&path, &prefs).is_err());
        assert_eq!(read(&path).unwrap(), saved);
        prefs.categories = vec![
            Category {
                name: "Custom".into(),
                extensions: vec!["txt".into()]
            };
            2
        ];
        assert!(write(&path, &prefs).is_err());
    }

    #[test]
    fn preferences_default_roundtrip_and_replace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let defaults = read(&path).unwrap();
        assert_eq!(defaults, Preferences::default());
        assert!(!path.exists());
        let first = Preferences {
            native_context_menu: false,
            collapsed: true,
            start_page: Page::Files,
            include_path: false,
            ..defaults
        };
        write(&path, &first).unwrap();
        assert_eq!(read(&path).unwrap(), first);
        let second = Preferences {
            start_page: Page::Settings,
            ..first
        };
        write(&path, &second).unwrap();
        assert_eq!(read(&path).unwrap(), second);
    }

    #[test]
    fn preferences_corruption_and_future_version_are_not_silent_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        for content in [
            "broken",
            r#"{"version":2,"collapsed":false,"start_page":"overview","include_path":true}"#,
            r#"{"version":1,"collapsed":false,"start_page":"invalid","include_path":true}"#,
        ] {
            std::fs::write(&path, content).unwrap();
            assert!(read(&path).is_err());
            assert!(write(&path, &Preferences::default()).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        }
        assert!(
            write(
                &path,
                &Preferences {
                    version: 2,
                    ..Preferences::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn preferences_failed_replace_preserves_existing_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        write(&path, &Preferences::default()).unwrap();
        let old = std::fs::read(&path).unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        assert!(
            write(
                &path,
                &Preferences {
                    collapsed: true,
                    ..Preferences::default()
                }
            )
            .is_err()
        );
        drop(lock);
        assert_eq!(std::fs::read(&path).unwrap(), old);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
