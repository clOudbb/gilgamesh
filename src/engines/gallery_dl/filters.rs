use super::{Check, Url, Value, json, site_for};
use crate::core::{Control, FilterField, Options};
use Control::{Choices, Date, Formats, Multiple, NumberRange, Tags, Text};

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
        group: "",
        requires: None,
    }
}

const fn extra(mut f: FilterField) -> FilterField {
    f.group = "更多站点选项";
    f
}

const fn requires(
    mut f: FilterField,
    key: &'static str,
    any: &'static [&'static str],
) -> FilterField {
    f.requires = Some((key, any));
    f
}

const fn advanced(key: &'static str, label: &'static str, hint: &'static str) -> FilterField {
    let mut f = field(key, label, hint, Text, None);
    f.group = "序号、子站点与自定义条件";
    f
}

const PIXIV: Option<&str> = Some("pixiv");
const X: Option<&str> = Some("twitter");
const PAW: Option<&str> = Some("pawchive");
const TOGGLE: Control = Choices(&[("on", "包含"), ("off", "排除")]);
const SWITCH: Control = Choices(&[("on", "开启"), ("off", "关闭")]);
const NOVELS: &[&str] = &["novel-user", "novel-bookmark"];
// gallery-dl util.EXTS_* plus the text formats emitted by Pixiv and X.
// These are shortcuts, not a whitelist of what extractors can download.
const FORMATS: Control = Formats(&[
    (
        "图片",
        &[
            "jpg", "jpeg", "png", "webp", "gif", "avif", "heic", "heif", "bmp", "svg", "psd", "ico",
        ],
    ),
    (
        "视频",
        &[
            "mp4", "m4v", "mov", "webm", "mkv", "ogv", "flv", "avi", "wmv",
        ],
    ),
    (
        "压缩包",
        &["zip", "rar", "7z", "tar", "gz", "bz2", "lzma", "xz"],
    ),
    ("文本", &["txt", "htm"]),
]);

pub(super) const FIELDS: &[FilterField] = &[
    field("from", "开始日期", "不限起始日", Date, None),
    field("until", "结束日期", "不限结束日", Date, None),
    field(
        "types",
        "文件类型",
        "其他扩展名，多个用逗号分隔",
        FORMATS,
        None,
    ),
    field(
        "tags",
        "包含标签",
        "匹配任一标签，用半角空格或逗号分隔",
        Tags,
        None,
    ),
    field(
        "omit",
        "排除标签",
        "与包含标签二选一，用半角空格或逗号分隔",
        Tags,
        None,
    ),
    field("total_bookmarks", "收藏数", "", NumberRange, PIXIV),
    field("total_view", "浏览数", "", NumberRange, PIXIV),
    field("total_comments", "评论数", "", NumberRange, PIXIV),
    field("page_count", "作品页数", "", NumberRange, PIXIV),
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
        PIXIV,
    ),
    field(
        "art_kind",
        "作品类别",
        "不限",
        Multiple(&[("illust", "插画"), ("manga", "漫画"), ("ugoira", "动图")]),
        PIXIV,
    ),
    field(
        "rating",
        "作品分级",
        "不限",
        Multiple(&[("General", "全年龄"), ("R-18", "R-18"), ("R-18G", "R-18G")]),
        PIXIV,
    ),
    field(
        "animation",
        "动图下载",
        "",
        Choices(&[("on", "ZIP"), ("original", "原始帧"), ("off", "排除")]),
        PIXIV,
    ),
    field("favorite_count", "点赞数", "", NumberRange, X),
    field("retweet_count", "转发数", "", NumberRange, X),
    field("reply_count", "回复数", "", NumberRange, X),
    field("quote_count", "引用数", "", NumberRange, X),
    field("bookmark_count", "书签数", "", NumberRange, X),
    field("view_count", "浏览数", "", NumberRange, X),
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
        X,
    ),
    field(
        "reposts",
        "转发",
        "",
        Choices(&[("on", "包含"), ("original", "用原帖数据"), ("off", "排除")]),
        X,
    ),
    field(
        "responses",
        "回复",
        "",
        Choices(&[("on", "包含"), ("self", "仅作者自回复"), ("off", "排除")]),
        X,
    ),
    field("movies", "视频", "", TOGGLE, X),
    field("quotes", "引用帖", "", TOGGLE, X),
    requires(
        field("quoted-expand", "补全引用帖", "", SWITCH, X),
        "quotes",
        &["on"],
    ),
    field("pinned", "置顶帖", "", TOGGLE, X),
    field(
        "assets",
        "文件来源",
        "默认全部",
        Multiple(&[
            ("file", "主文件"),
            ("attachments", "附件"),
            ("inline", "正文图片"),
        ]),
        PAW,
    ),
    field(
        "versions",
        "历史版本",
        "",
        Choices(&[("all", "全部"), ("unique", "仅不同文件"), ("off", "排除")]),
        PAW,
    ),
    requires(
        field(
            "order-revisions",
            "版本顺序",
            "",
            Choices(&[("desc", "从新到旧"), ("asc", "从旧到新")]),
            PAW,
        ),
        "versions",
        &["all", "unique"],
    ),
    field(
        "original",
        "下载内容",
        "",
        Choices(&[("on", "原件"), ("off", "仅预览图")]),
        PAW,
    ),
    field("paw_previews", "预览图回退", "", SWITCH, PAW),
    field(
        "deferred",
        "临时大文件",
        "",
        Choices(&[
            ("on", "包含"),
            ("only", "有大文件时仅取大文件"),
            ("off", "排除"),
        ]),
        PAW,
    ),
    field("count", "每作文件数", "", NumberRange, None),
    extra(field("pixiv_width", "作品宽度", "像素", NumberRange, PIXIV)),
    extra(field(
        "pixiv_height",
        "作品高度",
        "像素",
        NumberRange,
        PIXIV,
    )),
    extra(field(
        "is_bookmarked",
        "收藏状态",
        "",
        Choices(&[("on", "已收藏"), ("off", "未收藏")]),
        PIXIV,
    )),
    extra(field(
        "tag_language",
        "标签语言",
        "",
        Choices(&[
            ("japanese", "日语"),
            ("translated", "译文"),
            ("original", "原文与译文"),
        ]),
        PIXIV,
    )),
    extra(field(
        "pixiv_max",
        "提取作品数",
        "每个来源的提取上限，筛选前计数",
        Text,
        PIXIV,
    )),
    extra(requires(
        field("bookmark_cursor", "收藏起点", "起始收藏 ID", Text, PIXIV),
        "collections",
        &["favorite"],
    )),
    extra(requires(
        field("covers", "小说封面", "", TOGGLE, PIXIV),
        "collections",
        NOVELS,
    )),
    extra(requires(
        field("embeds", "小说插图", "", TOGGLE, PIXIV),
        "collections",
        NOVELS,
    )),
    extra(field("sanity", "补查作品", "", SWITCH, PIXIV)),
    extra(field("x_width", "媒体宽度", "像素", NumberRange, X)),
    extra(field("x_height", "媒体高度", "像素", NumberRange, X)),
    extra(field("duration", "视频时长", "秒", NumberRange, X)),
    extra(field("bitrate", "视频码率", "bit/s", NumberRange, X)),
    extra(field(
        "lang",
        "帖子语言",
        "语言代码，例如 zh, ja, en",
        Text,
        X,
    )),
    extra(field(
        "sensitive",
        "敏感标记",
        "",
        Choices(&[("on", "仅已标记"), ("off", "排除已标记")]),
        X,
    )),
    extra(field("x_previews", "视频预览图", "", TOGGLE, X)),
    extra(field(
        "size",
        "图片尺寸",
        "按选择顺序尝试，默认原图",
        Multiple(&[
            ("orig", "原图"),
            ("4096x4096", "4096"),
            ("large", "大"),
            ("medium", "中"),
            ("small", "小"),
        ]),
        X,
    )),
    extra(field("cards", "卡片图片", "", TOGGLE, X)),
    extra(requires(
        field(
            "cards-blacklist",
            "排除卡片",
            "卡片名称、域名或 名称:域名，用逗号分隔",
            Text,
            X,
        ),
        "cards",
        &["on"],
    )),
    extra(field("articles", "文章", "", TOGGLE, X)),
    extra(requires(
        field(
            "article_parts",
            "文章内容",
            "默认封面、媒体与元数据",
            Multiple(&[
                ("cover", "封面"),
                ("media", "媒体"),
                ("html", "HTML 数据"),
                ("metadata", "元数据"),
                ("document", "HTML 文件"),
            ]),
            X,
        ),
        "articles",
        &["on"],
    )),
    extra(field("expand", "展开讨论串", "", SWITCH, X)),
    extra(field("showmore", "展开更多", "", SWITCH, X)),
    extra(field("showreplies", "展开回复", "", SWITCH, X)),
    extra(field("ads", "广告帖", "", TOGGLE, X)),
    extra(field("twitpic", "TwitPic", "", TOGGLE, X)),
    extra(field(
        "unavailable",
        "不可用媒体",
        "",
        Choices(&[("on", "尝试下载"), ("off", "跳过")]),
        X,
    )),
    extra(field("unique", "帖子去重", "", SWITCH, X)),
    extra(field(
        "paw_max",
        "提取帖子数",
        "筛选和展开历史版本前的帖子上限",
        Text,
        PAW,
    )),
    extra(field(
        "duplicates",
        "保留重复项",
        "默认忽略帖内重复文件",
        Multiple(&[
            ("file", "主文件"),
            ("attachment", "附件"),
            ("inline", "正文图片"),
        ]),
        PAW,
    )),
    extra(field("paw_expand", "补全帖子", "", SWITCH, PAW)),
    advanced("posts", "作品序号", "例如 1-20 或 1,3,5-10"),
    advanced("files", "文件序号", "例如 2-10 或 1:24:3，受全局上限约束"),
    advanced("children", "子链接序号", "例如 1-5"),
    advanced("allow", "允许的子站点", "例如 pixiv 或 pixiv:artworks"),
    advanced("deny", "排除的子站点", "与允许的子站点二选一"),
    advanced("post_rule", "作品条件", "例如 score >= 50"),
    advanced(
        "file_rule",
        "文件条件",
        "例如 width >= 1920 && height >= 1080",
    ),
    advanced("child_rule", "子链接条件", "例如 category == pixiv"),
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

fn number_condition(key: &str, value: &str) -> Check<String> {
    let err = "筛选范围请填写非负整数";
    let (lower, upper) = value.split_once("..").ok_or(err)?;
    let parse = |n: &str| {
        if n.is_empty() {
            Ok(None)
        } else {
            n.parse::<u64>().map(Some).map_err(|_| err)
        }
    };
    let field = format!("locals().get({})", json!(key));
    let expr = match (parse(lower)?, parse(upper)?) {
        (Some(min), Some(max)) if min > max => return Err("筛选下限不能超过上限"),
        (Some(min), Some(max)) => format!("{min} <= {field} <= {max}"),
        (Some(min), None) => format!("{field} >= {min}"),
        (None, Some(max)) => format!("{field} <= {max}"),
        (None, None) => return Err(err),
    };
    Ok(format!("{field} is not None and {expr}"))
}

// gallery-dl combines a list of filters for the same target with AND.
fn add_filter(cfg: &mut Value, target: &str, expression: String) {
    let slot = &mut cfg[target];
    match slot {
        Value::Null => *slot = Value::String(expression),
        Value::Array(filters) => filters.push(Value::String(expression)),
        _ => *slot = Value::Array(vec![slot.take(), Value::String(expression)]),
    }
}

fn setting(value: &str) -> Value {
    match value {
        "on" | "all" => json!(true),
        "off" => json!(false),
        other => json!(other),
    }
}

pub(super) fn apply(options: &Options, url: &Url, cfg: &mut Value) -> Check<()> {
    let site = site_for(url.host_str().unwrap_or_default());
    // The profile extractor used posts before saved tasks had author options.
    // Explicit timeline selections below override this default.
    if site == Some("twitter") {
        cfg["extractor"]["twitter"]["include"] = json!(["tweets"]);
    }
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
    let selected = |key: &str, values: &[&str]| {
        fields
            .get(key)
            .is_some_and(|s| list(s).iter().any(|item| values.contains(item)))
    };
    if selected("art_kind", &["ugoira"]) && selected("animation", &["off"]) {
        return Err("已选择动图，请取消排除动图或调整作品类别");
    }
    for (key, v) in fields {
        let f = FIELDS
            .iter()
            .find(|f| f.key == key && f.available(site, selected))
            .ok_or("当前站点不支持这个条件")?;
        let items = list(v);
        if items.is_empty() || v.len() > 2048 || v.contains(char::is_control) {
            return Err("无效的作者筛选条件");
        }
        if let Choices(choices) | Multiple(choices) = f.control
            && (items.iter().any(|i| !choices.iter().any(|c| c.0 == *i))
                || matches!(f.control, Choices(_)) && !choices.iter().any(|c| c.0 == v))
        {
            return Err("无效的站点选项");
        }
        if f.control == NumberRange {
            let (target, name) = match f.key {
                "x_width" => ("file-filter", "width"),
                "x_height" => ("file-filter", "height"),
                "duration" | "bitrate" => ("file-filter", f.key),
                "pixiv_width" => ("post-filter", "width"),
                "pixiv_height" => ("post-filter", "height"),
                _ => ("post-filter", f.key),
            };
            add_filter(cfg, target, number_condition(name, v)?);
            continue;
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
                add_filter(
                    cfg,
                    "file-filter",
                    format!("extension.lower() in {}", json!(types)),
                );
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
                add_filter(
                    cfg,
                    "post-filter",
                    format!("{}({matches})", if key == "omit" { "not " } else { "" }),
                );
            }
            "tags" => cfg["tags-whitelist"] = json!(items),
            "omit" => cfg["tags-blacklist"] = json!(items),
            "posts" => cfg["post-range"] = json!(range(v, None)?),
            "files" => cfg["file-range"] = json!(range(v, options.numbers.get("limit").copied())?),
            "children" => cfg["child-range"] = json!(range(v, None)?),
            "allow" => cfg["whitelist"] = json!(items),
            "deny" => cfg["blacklist"] = json!(items),
            "art_kind" | "rating" | "lang" => {
                let name = if key == "art_kind" { "type" } else { key };
                add_filter(
                    cfg,
                    "post-filter",
                    format!("locals().get({}) in {}", json!(name), json!(items)),
                );
            }
            "is_bookmarked" | "sensitive" => {
                let test = match (key.as_str(), v.as_str()) {
                    (_, "on") => "is True",
                    ("sensitive", _) => "is not True",
                    _ => "is False",
                };
                add_filter(
                    cfg,
                    "post-filter",
                    format!("locals().get({}) {test}", json!(key)),
                );
            }
            "pixiv_max" | "paw_max" => {
                let n = v.parse::<u32>().map_err(|_| "提取数量请填写非负整数")?;
                if key == "pixiv_max" {
                    cfg["extractor"]["pixiv"]["max-posts"] = json!(n);
                    cfg["extractor"]["pixiv-novel"]["max-posts"] = json!(n);
                } else {
                    cfg["extractor"]["pawchive"]["max-posts"] = json!(n);
                }
            }
            "collections" => cfg["extractor"]["pixiv"]["include"] = json!(items),
            "tag_language" => {
                cfg["extractor"]["pixiv"]["tags"] = json!(v);
                cfg["extractor"]["pixiv-novel"]["tags"] = json!(v);
            }
            "bookmark_cursor" => {
                if !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err("收藏起点请填写数字 ID");
                }
                cfg["extractor"]["pixiv"]["favorite"]["cursor"] = json!(v);
            }
            "covers" | "embeds" => cfg["extractor"]["pixiv-novel"][key] = setting(v),
            "animation" => cfg["extractor"]["pixiv"]["ugoira"] = setting(v),
            "sanity" => cfg["extractor"]["pixiv"]["sanity"] = setting(v),
            "timeline" => cfg["extractor"]["twitter"]["include"] = json!(items),
            "reposts" => cfg["extractor"]["twitter"]["retweets"] = setting(v),
            "responses" => cfg["extractor"]["twitter"]["replies"] = setting(v),
            "movies" => cfg["extractor"]["twitter"]["videos"] = setting(v),
            "quotes" => cfg["extractor"]["twitter"]["quoted"] = setting(v),
            "x_previews" => cfg["extractor"]["twitter"]["previews"] = setting(v),
            "size" | "cards-blacklist" => cfg["extractor"]["twitter"][key] = json!(items),
            "articles" => {
                cfg["extractor"]["twitter"]["articles"] = match fields.get("article_parts") {
                    Some(parts) => json!(list(parts)),
                    None => setting(v),
                };
            }
            "article_parts" => (),
            "cards" | "quoted-expand" | "pinned" | "expand" | "showmore" | "showreplies"
            | "ads" | "twitpic" | "unavailable" | "unique" => {
                cfg["extractor"]["twitter"][key] = setting(v)
            }
            "assets" => cfg["extractor"]["pawchive"]["files"] = json!(items),
            "versions" => cfg["extractor"]["pawchive"]["revisions"] = setting(v),
            "paw_previews" => cfg["extractor"]["pawchive"]["previews"] = setting(v),
            "paw_expand" => cfg["extractor"]["pawchive"]["expand"] = setting(v),
            "duplicates" => cfg["extractor"]["pawchive"]["duplicates"] = json!(items),
            "original" | "deferred" | "order-revisions" => {
                cfg["extractor"]["pawchive"][key] = setting(v)
            }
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
            add_filter(cfg, target, comparison(v)?);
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
    fn legacy_twitter_profiles_without_author_options_still_fetch_posts() {
        let options: Options =
            serde_json::from_value(json!({"fresh":false, "numbers":{}})).unwrap();
        let mut cfg = json!({});
        apply(
            &options,
            &Url::parse("https://x.com/artist").unwrap(),
            &mut cfg,
        )
        .unwrap();
        assert_eq!(cfg["extractor"]["twitter"]["include"], json!(["tweets"]));
    }

    #[test]
    fn twitter_author_sources_survive_upstream_default_changes() {
        let profile = "https://x.com/artist";
        let defaults = config(profile, &[]).unwrap();
        assert_eq!(
            defaults["extractor"]["twitter"]["include"],
            json!(["tweets"])
        );
        let explicit = config(profile, &[("timeline", "media,replies,reposts")]).unwrap();
        assert_eq!(
            explicit["extractor"]["twitter"]["include"],
            json!(["media", "replies", "reposts"])
        );
        let other = config("https://www.pixiv.net/users/42", &[]).unwrap();
        assert!(other["extractor"]["twitter"].is_null());
    }

    #[test]
    fn twitter_combines_engagement_hashtags_and_file_filters_without_overwriting() {
        let cfg = config(
            "https://mobile.x.com/artist",
            &[
                ("favorite_count", "100..200"),
                ("reply_count", "..5"),
                ("tags", "#sky"),
                ("post_rule", "lang == ja"),
                ("types", "JPG，.mp4"),
                ("x_width", "1280.."),
                ("file_rule", "height >= 720"),
                ("responses", "self"),
                ("reposts", "original"),
                ("quotes", "on"),
                ("quoted-expand", "off"),
                ("articles", "on"),
                ("article_parts", "cover,document"),
            ],
        )
        .unwrap();
        assert_eq!(
            cfg["post-filter"],
            json!([
                r#"locals().get("favorite_count") is not None and 100 <= locals().get("favorite_count") <= 200"#,
                r#"locals().get("reply_count") is not None and locals().get("reply_count") <= 5"#,
                r#"("sky" in (locals().get('hashtags') or []))"#,
                r#"(locals()["lang"] == "ja")"#,
            ])
        );
        assert_eq!(
            cfg["file-filter"],
            json!([
                r#"extension.lower() in ["jpg","mp4"]"#,
                r#"locals().get("width") is not None and locals().get("width") >= 1280"#,
                r#"(locals()["height"] >= 720)"#,
            ])
        );
        assert_eq!(
            cfg["extractor"]["twitter"],
            json!({
                "include": ["tweets"],
                "replies": "self", "retweets": "original", "quoted": true, "quoted-expand": false,
                "articles": ["cover", "document"]
            })
        );
    }

    #[test]
    fn pixiv_filters_use_bookmarks_and_keep_novel_options_in_their_category() {
        let cfg = config(
            "https://www.pixiv.net/users/42",
            &[
                ("collections", "artworks,novel-user"),
                ("total_bookmarks", "0.."),
                ("total_view", "500.."),
                ("total_comments", "..10"),
                ("animation", "original"),
                ("tag_language", "translated"),
                ("covers", "on"),
                ("pixiv_max", "42"),
            ],
        )
        .unwrap();
        let post = cfg["post-filter"].as_array().unwrap();
        assert_eq!(post.len(), 3);
        assert!(
            post[0]
                .as_str()
                .unwrap()
                .contains(r#"get("total_bookmarks") >= 0"#)
        );
        assert!(
            post[1]
                .as_str()
                .unwrap()
                .contains(r#"get("total_comments") <= 10"#)
        );
        assert!(
            post[2]
                .as_str()
                .unwrap()
                .contains(r#"get("total_view") >= 500"#)
        );
        assert_eq!(cfg["extractor"]["pixiv"]["ugoira"], "original");
        assert_eq!(
            cfg["extractor"]["pixiv-novel"],
            json!({
                "covers": true, "max-posts": 42, "tags": "translated"
            })
        );
    }

    #[test]
    fn pawchive_keeps_distinct_file_and_duplicate_keys_and_custom_extensions() {
        let cfg = config(
            "https://pawchive.st/service/user/42",
            &[
                ("types", "7Z, .psd, .flac"),
                ("versions", "unique"),
                ("order-revisions", "asc"),
                ("deferred", "only"),
                ("assets", "attachments,file"),
                ("duplicates", "attachment"),
            ],
        )
        .unwrap();
        assert_eq!(
            cfg["file-filter"],
            r#"extension.lower() in ["7z","psd","flac"]"#
        );
        assert_eq!(
            cfg["extractor"]["pawchive"],
            json!({
                "revisions": "unique", "order-revisions": "asc", "deferred": "only",
                "files": ["attachments", "file"], "duplicates": ["attachment"]
            })
        );
    }

    #[test]
    fn reject_invalid_bounds_unavailable_controls_and_incompatible_choices() {
        let pixiv = "https://www.pixiv.net/users/42";
        let x = "https://twitter.com/artist";
        for bad in [
            "..",
            "5..4",
            "-1..",
            "1.2..",
            "2..3..4",
            "0..1 or True",
            "0..18446744073709551616",
        ] {
            assert!(config(x, &[("favorite_count", bad)]).is_err(), "{bad}");
        }
        for (site, key, value) in [
            (x, "total_bookmarks", "1.."),
            (x, "responses", "yes"),
            (x, "quoted-expand", "on"),
            (x, "article_parts", "document"),
            (pixiv, "favorite_count", "1.."),
            (pixiv, "covers", "on"),
            (pixiv, "pixiv_max", "-2"),
            ("https://example.org/artist", "view_count", "1.."),
        ] {
            assert!(config(site, &[(key, value)]).is_err(), "{key}");
        }
        assert!(config(pixiv, &[("animation", "off"), ("art_kind", "ugoira")]).is_err());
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
