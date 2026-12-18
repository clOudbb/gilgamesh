use super::{Check, Url, Value, json, site_for};
use crate::core::{Control, FilterField, Options};
use Control::{Choices, Date, Multiple, Text};

const fn field(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    control: Control,
    site: Option<&'static str>,
) -> FilterField {
    FilterField {
        key,
        label,
        hint,
        control,
        site,
    }
}
const TOGGLE: &[(&str, &str)] = &[("on", "包含"), ("off", "排除")];
pub(super) const FIELDS: &[FilterField] = &[
    field("from", "开始日期", "不限起始日", Date, None),
    field("until", "结束日期", "不限结束日", Date, None),
    field("types", "文件类型", "jpg, png, webp, gif …", Text, None),
    field("tags", "包含标签", "任意一个匹配，用逗号分隔", Text, None),
    field("omit", "排除标签", "与包含标签二选一", Text, None),
    field(
        "collections",
        "作品来源",
        "默认下载作品",
        Multiple(&[
            ("artworks", "作品"),
            ("avatar", "头像"),
            ("background", "背景"),
            ("favorite", "收藏"),
            ("sketch", "速写"),
            ("novel-user", "小说"),
            ("novel-bookmark", "收藏的小说"),
        ]),
        Some("pixiv"),
    ),
    field(
        "tag_language",
        "标签语言",
        "",
        Choices(&[
            ("japanese", "日语"),
            ("translated", "译文"),
            ("original", "两者"),
        ]),
        Some("pixiv"),
    ),
    field("animation", "动图", "", Choices(TOGGLE), Some("pixiv")),
    field(
        "timeline",
        "内容来源",
        "默认下载帖子",
        Multiple(&[
            ("tweets", "帖子"),
            ("media", "媒体"),
            ("photos", "照片"),
            ("videos", "视频"),
            ("replies", "含回复"),
            ("reposts", "转发"),
            ("highlights", "精选"),
            ("articles", "文章"),
            ("avatar", "头像"),
            ("background", "背景"),
            ("info", "资料"),
        ]),
        Some("twitter"),
    ),
    field("reposts", "转发", "", Choices(TOGGLE), Some("twitter")),
    field("responses", "回复", "", Choices(TOGGLE), Some("twitter")),
    field("movies", "视频", "", Choices(TOGGLE), Some("twitter")),
    field("quotes", "引用帖", "", Choices(TOGGLE), Some("twitter")),
    field("cards", "卡片图片", "", Choices(TOGGLE), Some("twitter")),
    field(
        "versions",
        "历史版本",
        "",
        Choices(&[("all", "全部"), ("unique", "仅不同文件"), ("off", "排除")]),
        Some("pawchive"),
    ),
    field(
        "assets",
        "文件来源",
        "默认全部",
        Multiple(&[
            ("file", "主文件"),
            ("attachments", "附件"),
            ("inline", "正文图片"),
        ]),
        Some("pawchive"),
    ),
    field("posts", "作品序号", "例如 1-20 或 1,3,5-10", Text, None),
    field(
        "files",
        "文件序号",
        "例如 2-10 或 1:24:3，受全局上限约束",
        Text,
        None,
    ),
    field("children", "子链接序号", "例如 1-5", Text, None),
    field(
        "allow",
        "允许的子站点",
        "例如 pixiv 或 pixiv:artworks",
        Text,
        None,
    ),
    field("deny", "排除的子站点", "与允许的子站点二选一", Text, None),
    field("post_rule", "作品条件", "例如 score >= 50", Text, None),
    field(
        "file_rule",
        "文件条件",
        "例如 width >= 1920 && height >= 1080",
        Text,
        None,
    ),
    field(
        "child_rule",
        "子链接条件",
        "例如 category == pixiv",
        Text,
        None,
    ),
];

fn list(value: &str) -> Vec<&str> {
    value
        .split([',', '，'])
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect()
}

// gallery-dl uses exclusive UTC boundaries. The calendar presents inclusive days.
fn boundary(day: &str, start: bool) -> Check<String> {
    let err = "无效的发布日期";
    if day.len() != 10 || !day.is_ascii() {
        return Err(err);
    }
    let mut parts = day.split('-').map(|s| s.parse::<u32>().map_err(|_| err));
    let (mut y, mut m, mut d) = (
        parts.next().ok_or(err)??,
        parts.next().ok_or(err)??,
        parts.next().ok_or(err)??,
    );
    let days = |y: u32, m: u32| match m {
        4 | 6 | 9 | 11 => 30,
        2 if y.is_multiple_of(400) || (y.is_multiple_of(4) && !y.is_multiple_of(100)) => 29,
        2 => 28,
        _ => 31,
    };
    if !(2..9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=days(y, m)).contains(&d)
        || format!("{y:04}-{m:02}-{d:02}") != day
    {
        return Err(err);
    }
    if start {
        if d == 1 {
            if m == 1 {
                y -= 1;
                m = 12
            } else {
                m -= 1
            }
            d = days(y, m);
        } else {
            d -= 1
        }
        Ok(format!("{y:04}-{m:02}-{d:02}T23:59:59.999999"))
    } else {
        if d == days(y, m) {
            d = 1;
            if m == 12 {
                y += 1;
                m = 1
            } else {
                m += 1
            }
        } else {
            d += 1
        }
        Ok(format!("{y:04}-{m:02}-{d:02}T00:00:00"))
    }
}

fn range(value: &str, limit: Option<u32>) -> Check<String> {
    let err = "序号请使用正整数、区间或切片，例如 1,3-5,7:20:2";
    let mut ranges = Vec::new();
    for part in list(value) {
        let slice = part.contains(':');
        let parts = part
            .split(if slice { ':' } else { '-' })
            .map(str::trim)
            .collect::<Vec<_>>();
        if parts.len() > if slice { 3 } else { 2 } {
            return Err(err);
        }
        let number = |i: usize, default: u64| -> Check<u64> {
            match parts.get(i) {
                None | Some(&"") => Ok(default),
                Some(s) => s
                    .parse::<u32>()
                    .ok()
                    .filter(|&n| n > 0)
                    .map(u64::from)
                    .ok_or(err),
            }
        };
        let low = number(0, 1)?;
        let high = if parts.len() == 1 {
            low
        } else {
            number(1, u64::MAX)? - u64::from(slice)
        };
        let step = number(2, 1)?;
        if high < low {
            return Err(err);
        }
        if let Some(max) = limit {
            let end = high.min(u64::from(max));
            if low <= end {
                ranges.push(format!("{low}:{}:{step}", end + 1))
            }
        } else {
            ranges.push(part.to_string())
        }
    }
    if ranges.is_empty() {
        return Err("文件序号超出全局文件上限");
    }
    Ok(ranges.join(","))
}

// Compile only field comparisons. Never evaluate user-supplied Python or CLI fragments.
fn comparison(input: &str) -> Check<String> {
    let err = "请使用 字段 >= 数值 或 字段 == 文本，多个条件用 && 连接";
    let mut conditions = vec![];
    for part in input.split("&&") {
        let (key, op, val) = ["==", "!=", ">=", "<=", ">", "<"]
            .into_iter()
            .find_map(|op| part.split_once(op).map(|(k, v)| (k.trim(), op, v.trim())))
            .ok_or(err)?;
        if !key.starts_with(|c: char| c.is_ascii_alphabetic())
            || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || val.is_empty()
        {
            return Err(err);
        }
        let literal = match val.parse::<i64>() {
            Ok(n) => n.to_string(),
            Err(_) if matches!(op, "==" | "!=") => json!(val).to_string(),
            _ => return Err(err),
        };
        conditions.push(format!("(locals()[{}] {op} {literal})", json!(key)));
    }
    Ok(conditions.join(" and "))
}

pub(super) fn apply(options: &Options, url: &Url, cfg: &mut Value) -> Check<()> {
    let site = site_for(url.host_str().unwrap_or_default());
    let Some(fields) = &options.author else {
        return Ok(());
    };
    if let (Some(start), Some(end)) = (fields.get("from"), fields.get("until"))
        && start > end
    {
        return Err("开始日期不能晚于结束日期");
    }
    if fields.contains_key("tags") && fields.contains_key("omit") {
        return Err("包含标签与排除标签只能选择一种");
    }
    if fields.contains_key("allow") && fields.contains_key("deny") {
        return Err("允许和排除子站点只能选择一种");
    }
    for (key, v) in fields {
        let f = FIELDS
            .iter()
            .find(|f| f.key == key && (f.site.is_none() || f.site == site))
            .ok_or("当前站点不支持这个条件")?;
        let items = list(v);
        if items.is_empty() || v.len() > 2048 || v.contains(char::is_control) {
            return Err("无效的作者筛选条件");
        }
        if let Choices(choices) | Multiple(choices) = f.control
            && (items.iter().any(|i| !choices.iter().any(|c| c.0 == *i))
                || matches!(f.control, Choices(_)) && items.len() != 1)
        {
            return Err("无效的站点选项");
        }
        match key.as_str() {
            "from" => cfg["date-after"] = json!(boundary(v, true)?),
            "until" => cfg["date-before"] = json!(boundary(v, false)?),
            "types" => {
                let types = items
                    .iter()
                    .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
                    .collect::<Vec<_>>();
                if types
                    .iter()
                    .any(|ext| ext.is_empty() || !ext.chars().all(|c| c.is_ascii_alphanumeric()))
                {
                    return Err("请输入文件扩展名，例如 jpg, png");
                }
                cfg["file-filter"] = json!(format!("extension.lower() in {}", json!(types)));
            }
            "tags" | "omit" if site == Some("twitter") => {
                let matches = items
                    .iter()
                    .map(|i| {
                        format!(
                            "{} in (locals().get('hashtags') or [])",
                            json!(i.trim_start_matches('#'))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" or ");
                cfg["post-filter"] = json!(format!(
                    "{}({matches})",
                    if key == "omit" { "not " } else { "" }
                ));
            }
            "tags" => cfg["tags-whitelist"] = json!(items),
            "omit" => cfg["tags-blacklist"] = json!(items),
            "posts" => cfg["post-range"] = json!(range(v, None)?),
            "files" => cfg["file-range"] = json!(range(v, options.numbers.get("limit").copied())?),
            "children" => cfg["child-range"] = json!(range(v, None)?),
            "allow" => cfg["whitelist"] = json!(items),
            "deny" => cfg["blacklist"] = json!(items),
            "collections" => cfg["extractor"]["pixiv"]["include"] = json!(items),
            "tag_language" => cfg["extractor"]["pixiv"]["tags"] = json!(v),
            "quotes" => cfg["extractor"]["twitter"]["quoted"] = json!(v == "on"),
            "cards" => cfg["extractor"]["twitter"]["cards"] = json!(v == "on"),
            "versions" => {
                cfg["extractor"]["pawchive"]["revisions"] = match v.as_str() {
                    "unique" => json!("unique"),
                    "all" => json!(true),
                    _ => json!(false),
                }
            }
            "animation" => cfg["extractor"]["pixiv"]["ugoira"] = json!(v == "on"),
            "timeline" => cfg["extractor"]["twitter"]["include"] = json!(items),
            "reposts" => cfg["extractor"]["twitter"]["retweets"] = json!(v == "on"),
            "responses" => cfg["extractor"]["twitter"]["replies"] = json!(v == "on"),
            "movies" => cfg["extractor"]["twitter"]["videos"] = json!(v == "on"),
            "assets" => cfg["extractor"]["pawchive"]["files"] = json!(items),
            "post_rule" | "file_rule" | "child_rule" => (),
            _ => return Err("未知筛选条件"),
        }
    }
    for (k, target) in [
        ("post_rule", "post-filter"),
        ("file_rule", "file-filter"),
        ("child_rule", "child-filter"),
    ] {
        if let Some(v) = fields.get(k) {
            let expr = comparison(v)?;
            cfg[target] = match cfg[target].as_str() {
                Some(existing) => json!([existing, expr]),
                None => json!(expr),
            };
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(site: &str, params: &[(&str, &str)]) -> Check<Value> {
        let options = Options {
            author: Some(
                params
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            ),
            numbers: [("limit".to_owned(), 10)].into(),
            ..Default::default()
        };
        let mut cfg = json!({});
        apply(&options, &Url::parse(site).unwrap(), &mut cfg)?;
        Ok(cfg)
    }

    #[test]
    fn source_mode_catches_known_profiles_without_restricting_other_extractors() {
        use crate::core::EnginePort;
        let engine = super::super::Gallery::new(std::env::temp_dir());
        for link in [
            "https://www.pixiv.net/users/1234/",
            "https://x.com/artist",
            "https://pawchive.pw/service/user/42",
        ] {
            let mut url = Url::parse(link).unwrap();
            assert!(engine.prepare_source(&mut url, false).is_err());
            assert!(engine.prepare_source(&mut url, true).is_ok());
            assert!(!url.path().ends_with('/'));
        }
        for link in [
            "https://x.com/somebody/status/42",
            "https://www.pixiv.net/artworks/1234",
            "https://other.test/test.JPG?q=1",
        ] {
            let mut url = Url::parse(link).unwrap();
            assert!(engine.prepare_source(&mut url, true).is_err());
            assert!(engine.prepare_source(&mut url, false).is_ok());
        }
        assert!(
            engine
                .prepare_source(&mut Url::parse("https://other.test/artist").unwrap(), true)
                .is_ok()
        );
        assert!(
            engine
                .validate_limits(&[("min".into(), 2), ("max".into(), 1)].into())
                .is_err()
        );
    }

    #[test]
    fn dates_include_both_days_and_preserve_native_stop_boundaries() {
        let pixiv = "https://www.pixiv.net/users/123";
        let cfg = config(
            pixiv,
            &[
                ("from", "2024-03-01"),
                ("until", "2024-12-31"),
                ("collections", "artworks,avatar"),
                ("tags", "sky, night"),
            ],
        )
        .unwrap();
        assert_eq!(cfg["date-after"], "2024-02-29T23:59:59.999999");
        assert_eq!(cfg["date-before"], "2025-01-01T00:00:00");
        assert_eq!(
            cfg["extractor"]["pixiv"]["include"],
            json!(["artworks", "avatar"])
        );
        assert_eq!(cfg["tags-whitelist"], json!(["sky", "night"]));
        assert!(config(pixiv, &[("from", "2023-02-29")]).is_err());
        assert!(config(pixiv, &[("from", "2024-03-02"), ("until", "2024-03-01")]).is_err());
        assert!(config(pixiv, &[("from", "2024-03-01"), ("until", "2024-03-01")]).is_ok());
    }

    #[test]
    fn author_filters_compose_and_cannot_bypass_globals_or_inject_expressions() {
        let x = "https://x.com/artist";
        let cfg = config(
            x,
            &[
                ("types", "PNG,.jpg"),
                ("file_rule", "width >= 640 && height > 10"),
                ("files", "1,3-20,5:15:3"),
                ("movies", "off"),
                ("tags", "#sky"),
            ],
        )
        .unwrap();
        assert_eq!(cfg["file-range"], "1:2:1,3:11:1,5:11:3");
        assert_eq!(cfg["extractor"]["twitter"]["videos"], false);
        assert!(cfg["post-filter"].as_str().unwrap().contains("hashtags"));
        assert_eq!(
            cfg["file-filter"],
            json!([
                r#"extension.lower() in ["png","jpg"]"#,
                r#"(locals()["width"] >= 640) and (locals()["height"] > 10)"#
            ])
        );
        for (key, value) in [
            ("files", "11-"),
            ("posts", "1:9:0"),
            ("children", "8-1"),
            ("assets", "file"),
            ("types", "jpg')"),
            ("post_rule", "__import__('os') == 3"),
            ("post_rule", "width > 2 or True"),
            ("unknown", "true"),
        ] {
            assert!(config(x, &[(key, value)]).is_err(), "{key} {value}");
        }
        assert!(config(x, &[("tags", "a"), ("omit", "b")]).is_err());
        let mut plain = json!({"file-range":"1-3"});
        apply(
            &Options::default(),
            &Url::parse("https://example.org/file.jpg").unwrap(),
            &mut plain,
        )
        .unwrap();
        assert_eq!(plain, json!({"file-range":"1-3"}));
    }
}
