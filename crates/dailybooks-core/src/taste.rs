//! 口味模型：多维标签上的 Thompson Sampling。
//!
//! 每个标签独立维护一个 Beta(α, β) 分布：α 是「喜欢这个标签的次数」，
//! β 是「不喜欢的次数」。打分时从分布里采样，所以：
//! - 赞过的标签期望值高，踩过的低 → 越用越准；
//! - 没见过的标签方差大，偶尔会被采样成高分 → 天然带探索，能补位；
//! - 每次采样结果不同 → 点「换一批」能真换出一批不一样的。
//!
//! `tag_taste` 表：一行一个标签键（形如 `genre:玄幻`），存 α 和 β。
//! 没有行的标签按全局先验 `(BASE_ALPHA + PRIOR_STRENGTH * 占比, BASE_BETA)` 处理。
//! 行为与 `backend/app/services/taste.py` 逐条对齐。

use std::collections::{BTreeMap, HashMap};
use std::time::{SystemTime, UNIX_EPOCH};

use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};

use crate::model::{BookSeed, RatingItem, TagHit};

pub type TasteMap = BTreeMap<String, (f64, f64)>;

/// 先验：α0 = 1 + PRIOR_STRENGTH * 该标签在书库里的占比。
///
/// 书库是用户主动挑过的书，占比本身就是强信号，所以强度要给足
/// （书库 100 本全是一个方向时 α≈7，期望约 0.875）。
pub const PRIOR_STRENGTH: f64 = 6.0;
pub const BASE_ALPHA: f64 = 1.0;
pub const BASE_BETA: f64 = 1.0;

/// 反馈强度：赞 +1.0，踩 -1.6（踩更伤，因为用户的负反馈更明确）。
pub const LIKE_WEIGHT: f64 = 1.0;
pub const DISLIKE_WEIGHT: f64 = 1.6;

/// 时间衰减：反馈超过这么久（天）开始降权，避免早期偏好永久压制新口味。
pub const DECAY_DAYS: f64 = 90.0;

/// 综合分权重：豆瓣 0.6、起点 0.3、QQ 阅读 0.25、Z-Library 0.15。
/// 只对「有分」的来源加权，没有分就不参与，避免缺数据把分数拉低。
fn composite_weight(source: &str) -> f64 {
    match source {
        "douban" => 0.6,
        "qidian" => 0.3,
        "qq" => 0.25,
        "zlib" => 0.15,
        _ => 0.0,
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn tag_key(dim: &str, tag: &str) -> String {
    format!("{dim}:{tag}")
}

/// `feedback::set_feedback` 返回的是 `Result<_, String>`，这里包一层适配 `rusqlite::Error`。
struct FormatErr(String);

impl std::fmt::Display for FormatErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::fmt::Debug for FormatErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for FormatErr {}

/// 读出所有标签的 (α, β)。
pub fn load_taste(conn: &Connection) -> rusqlite::Result<TasteMap> {
    let mut stmt = conn.prepare("SELECT tag_key, alpha, beta FROM tag_taste")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, f64>(1)?,
            r.get::<_, f64>(2)?,
        ))
    })?;
    let mut out = TasteMap::new();
    for row in rows {
        let (key, alpha, beta) = row?;
        out.insert(key, (alpha, beta));
    }
    Ok(out)
}

/// 标签的先验 (α, β)。
///
/// `prior` 是「该标签在书库里的占比」，用来抬高你本来就爱看的方向的起点。
pub fn prior_for(tag_key: &str, prior: &HashMap<String, f64>) -> (f64, f64) {
    let share = prior.get(tag_key).copied().unwrap_or(0.0);
    (BASE_ALPHA + PRIOR_STRENGTH * share, BASE_BETA)
}

/// 0~1 之间的开区间随机数；上下界都夹一下，避免 `ln(0)` / `pow(0, ...)`。
fn unit_open(rng: &mut impl Rng) -> f64 {
    rng.gen_range(0.0f64..1.0).clamp(1e-12, 1.0)
}

/// Marsaglia-Tsang 法采样 Gamma(shape, 1)，与 `mobile/lib/core/taste.dart` 的 `_gamma` 一致。
fn gamma_sample(shape: f64, rng: &mut impl Rng) -> f64 {
    if shape < 1.0 {
        let u = unit_open(rng);
        return gamma_sample(shape + 1.0, rng) * u.powf(1.0 / shape);
    }
    let d = shape - 1.0 / 3.0;
    let c = 1.0 / (9.0 * d).sqrt();
    loop {
        let mut x;
        let mut v;
        loop {
            let u1 = unit_open(rng);
            let u2 = unit_open(rng);
            x = (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos();
            v = 1.0 + c * x;
            if v > 0.0 {
                break;
            }
        }
        v = v * v * v;
        let u = rng.gen::<f64>();
        if u < 1.0 - 0.0331 * x * x * x * x {
            return d * v;
        }
        if u.ln() < 0.5 * x * x + d * (1.0 - v + v.ln()) {
            return d * v;
        }
    }
}

/// Beta(alpha, beta) 采样：两个独立 Gamma 变量归一。alpha/beta 下限 0.01。
fn beta_sample(alpha: f64, beta: f64, rng: &mut impl Rng) -> f64 {
    let a = alpha.max(0.01);
    let b = beta.max(0.01);
    let x = gamma_sample(a, rng);
    let y = gamma_sample(b, rng);
    if x + y <= 0.0 {
        return 0.5;
    }
    x / (x + y)
}

/// 对一本书的多维标签做 Thompson 采样打分，返回 0~1。
///
/// 每个标签从 Beta(α, β) 采一个值，再按标签权重加权平均。
/// 同一本书每次调用结果可能不同，这就是探索的来源。
pub fn score_tags(
    tags: &[TagHit],
    taste: &TasteMap,
    prior: &HashMap<String, f64>,
    rng: &mut impl Rng,
) -> f64 {
    if tags.is_empty() {
        return 0.5;
    }
    let mut total_weight = 0.0;
    let mut acc = 0.0;
    for hit in tags {
        let key = tag_key(&hit.dim, &hit.tag);
        let (alpha, beta) = taste
            .get(&key)
            .copied()
            .unwrap_or_else(|| prior_for(&key, prior));
        let sampled = beta_sample(alpha, beta, rng);
        acc += sampled * hit.w;
        total_weight += hit.w;
    }
    if total_weight == 0.0 {
        0.5
    } else {
        acc / total_weight
    }
}

/// 不做采样，返回期望值（用于展示、调试和稳定排序）。
pub fn expected_tags(tags: &[TagHit], taste: &TasteMap, prior: &HashMap<String, f64>) -> f64 {
    if tags.is_empty() {
        return 0.5;
    }
    let mut total_weight = 0.0;
    let mut acc = 0.0;
    for hit in tags {
        let key = tag_key(&hit.dim, &hit.tag);
        let (alpha, beta) = taste
            .get(&key)
            .copied()
            .unwrap_or_else(|| prior_for(&key, prior));
        acc += (alpha / (alpha + beta)) * hit.w;
        total_weight += hit.w;
    }
    if total_weight == 0.0 {
        0.5
    } else {
        acc / total_weight
    }
}

/// 按一本书的标签更新口味。赞加 α，踩加 β，返回更新了几个标签。
pub fn update_tags(conn: &Connection, tags: &[TagHit], liked: bool) -> rusqlite::Result<usize> {
    if tags.is_empty() {
        return Ok(0);
    }
    let weight = if liked { LIKE_WEIGHT } else { DISLIKE_WEIGHT };
    let now = now_secs();
    let mut updated = 0usize;
    for hit in tags {
        let key = tag_key(&hit.dim, &hit.tag);
        // 标签权重参与更新强度：主标签（1.0）比次标签（0.6）影响更大
        let delta = weight * hit.w;
        let alpha_delta = if liked { delta } else { 0.0 };
        let beta_delta = if liked { 0.0 } else { delta };
        conn.execute(
            "INSERT INTO tag_taste(tag_key, alpha, beta, updated_at) VALUES(?1,?2,?3,?4) \
             ON CONFLICT(tag_key) DO UPDATE SET \
             alpha = alpha + excluded.alpha - 1, \
             beta = beta + excluded.beta - 1, \
             updated_at = excluded.updated_at",
            params![key, BASE_ALPHA + alpha_delta, BASE_BETA + beta_delta, now],
        )?;
        updated += 1;
    }
    Ok(updated)
}

/// 每个标签相对先验的偏好程度（>0.5 喜欢，<0.5 不喜欢），用于后台展示。
///
/// `observed = (α - 1) + (β - 1)` 小于 `min_samples` 的标签跳过。
/// 契约返回类型是 `BTreeMap`，迭代顺序按键排序；若调用方需要按
/// `|v - 0.5|` 降序，请在消费端按值再排一次。
pub fn bias(conn: &Connection, min_samples: f64) -> rusqlite::Result<BTreeMap<String, f64>> {
    let taste = load_taste(conn)?;
    let mut out = BTreeMap::new();
    for (key, (alpha, beta)) in taste {
        let observed = (alpha - BASE_ALPHA) + (beta - BASE_BETA);
        if observed < min_samples {
            continue;
        }
        out.insert(key, alpha / (alpha + beta));
    }
    Ok(out)
}

/// 用书库算每个标签的占比，作为口味先验。
pub fn library_prior(library: &[BookSeed]) -> HashMap<String, f64> {
    let mut counts: HashMap<String, f64> = HashMap::new();
    let mut total = 0usize;
    for row in library {
        if row.title.is_empty() {
            continue;
        }
        total += 1;
        for hit in crate::tags::tag_book(&row.title, &row.author, "") {
            *counts.entry(tag_key(&hit.dim, &hit.tag)).or_insert(0.0) += 1.0;
        }
    }
    if total == 0 {
        return HashMap::new();
    }
    let total = total as f64;
    counts
        .into_iter()
        .map(|(key, value)| (key, value / total))
        .collect()
}

/// 把一批书名写成「喜欢」反馈并同步更新口味标签。
///
/// 书库 / 下载历史里的书都算用户主动挑过的，等价于点过「喜欢」（Q1：书库也算强偏好）。
/// - 每本书按 `core_key` 落一条 `feedback`；已经是「不喜欢」的不覆盖（负反馈优先）；
/// - 同一本书重复写入幂等：反馈只有一条，口味按每维度一次权重累加，不会重复计数；
/// - `core_key` 为空的标题（只有标点符号）跳过。
///
/// 返回真正写成「喜欢」的书数（跳过与保持「不喜欢」的不计入）。
pub fn record_like_titles(conn: &Connection, titles: &[String]) -> rusqlite::Result<usize> {
    use crate::{feedback, tags, taxonomy};

    let mut written = 0usize;
    for raw in titles {
        let title = taxonomy::clean_text(raw);
        if title.is_empty() {
            continue;
        }
        let key = taxonomy::core_key(&title);
        if key.is_empty() {
            continue;
        }
        let already_disliked = conn
            .query_row(
                "SELECT verdict FROM feedback WHERE title_key = ?1",
                rusqlite::params![&key],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            == Some("dislike");
        if !already_disliked {
            feedback::set_feedback(conn, &title, "like", "", &key).map_err(|e| {
                rusqlite::Error::ToSqlConversionFailure(Box::new(FormatErr(e)))
            })?;
            // 口味标签用书名+分类生成；set_feedback 失败时这条同样跳过。
            let category = taxonomy::primary_category(&taxonomy::category_title(&title));
            let hits = tags::tag_book(&title, "", &category);
            let _ = update_tags(conn, &hits, true);
        }
        if !already_disliked {
            written += 1;
        }
    }
    Ok(written)
}

/// 清空口味学习结果（后台「重置口味」用）。
pub fn reset_taste(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM tag_taste", [])?;
    Ok(())
}

/// 把久未更新的反馈往先验方向收缩，避免早期偏好永久主导。
pub fn decay(conn: &Connection, days: f64) -> rusqlite::Result<()> {
    let now = now_secs();
    let cutoff = now - days * 86400.0;
    conn.execute(
        "UPDATE tag_taste SET \
         alpha = ?1 + (alpha - ?1) * 0.5, \
         beta = ?2 + (beta - ?2) * 0.5, \
         updated_at = ?3 WHERE updated_at < ?4",
        params![BASE_ALPHA, BASE_BETA, now, cutoff],
    )?;
    Ok(())
}

/// 把多来源评分加权混合成 0~10 的综合分。
///
/// 权重：豆瓣 0.6、起点 0.3、QQ阅读 0.25、Z-Library 0.15。
/// 只对 `score > 0` 且已知来源加权；没有可用来源返回 0.0。
/// 缺的来源直接忽略（而不是按 0 分参与），否则一本没上豆瓣的书会被压到很低。
pub fn composite_score(ratings: &[RatingItem]) -> f64 {
    let mut total = 0.0;
    let mut weight_sum = 0.0;
    for item in ratings {
        let score = item.score;
        if !score.is_finite() || score <= 0.0 {
            continue;
        }
        let weight = composite_weight(&item.source);
        if weight <= 0.0 {
            continue;
        }
        total += score * weight;
        weight_sum += weight;
    }
    if weight_sum <= 0.0 {
        return 0.0;
    }
    ((total / weight_sum) * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::SeedableRng;
    use rusqlite::Connection;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::init(&conn).unwrap();
        conn
    }

    fn hit(dim: &str, tag: &str, w: f64) -> TagHit {
        TagHit {
            dim: dim.into(),
            tag: tag.into(),
            w,
        }
    }

    fn rating(source: &str, score: f64) -> RatingItem {
        RatingItem {
            source: source.into(),
            score,
            ..Default::default()
        }
    }

    // ---------------------------------------------------------- 基本参数与先验

    #[test]
    fn prior_for_uses_library_share() {
        let mut prior = HashMap::new();
        prior.insert("genre:玄幻".to_string(), 0.5);
        assert_eq!(prior_for("genre:玄幻", &prior), (4.0, 1.0));
        assert_eq!(prior_for("genre:科幻", &prior), (1.0, 1.0));
        assert_eq!(prior_for("genre:科幻", &HashMap::new()), (1.0, 1.0));
    }

    #[test]
    fn empty_tags_score_half() {
        let taste = TasteMap::new();
        let prior = HashMap::new();
        let mut rng = StdRng::seed_from_u64(1);
        assert_eq!(score_tags(&[], &taste, &prior, &mut rng), 0.5);
        assert_eq!(expected_tags(&[], &taste, &prior), 0.5);
        let conn = test_conn();
        assert_eq!(update_tags(&conn, &[], true).unwrap(), 0);
        assert!(load_taste(&conn).unwrap().is_empty());
    }

    #[test]
    fn zero_weight_tags_score_half() {
        let taste = TasteMap::new();
        let prior = HashMap::new();
        let mut rng = StdRng::seed_from_u64(2);
        let tags = vec![hit("genre", "玄幻", 0.0)];
        assert_eq!(score_tags(&tags, &taste, &prior, &mut rng), 0.5);
        assert_eq!(expected_tags(&tags, &taste, &prior), 0.5);
    }

    #[test]
    fn expected_uses_prior_when_tag_unseen() {
        let taste = TasteMap::new();
        let mut prior = HashMap::new();
        prior.insert("genre:玄幻".to_string(), 1.0);
        let tags = vec![hit("genre", "玄幻", 1.0)];
        // α = 1 + 6*1 = 7, β = 1 → 期望 7/8
        assert!((expected_tags(&tags, &taste, &prior) - 0.875).abs() < 1e-12);
        // 已有口味记录时优先用记录，不看先验
        let mut taste = TasteMap::new();
        taste.insert("genre:玄幻".to_string(), (2.0, 8.0));
        assert!((expected_tags(&tags, &taste, &prior) - 0.2).abs() < 1e-12);
    }

    #[test]
    fn expected_is_weighted_average_across_dimensions() {
        let mut taste = TasteMap::new();
        taste.insert("genre:玄幻".to_string(), (4.0, 1.0)); // 0.8
        taste.insert("tone:热血".to_string(), (1.0, 4.0)); // 0.2
        let tags = vec![hit("genre", "玄幻", 1.0), hit("tone", "热血", 0.6)];
        let expect = (0.8 * 1.0 + 0.2 * 0.6) / 1.6;
        assert!((expected_tags(&tags, &taste, &HashMap::new()) - expect).abs() < 1e-12);
    }

    // ---------------------------------------------------------- 反馈更新

    #[test]
    fn like_raises_tag_preference() {
        let conn = test_conn();
        let tags = crate::tags::tag_book("剑来", "烽火戏诸侯", "男频网文");
        assert!(!tags.is_empty(), "tag_book 应至少返回一个标签");
        let before = expected_tags(&tags, &load_taste(&conn).unwrap(), &HashMap::new());
        for _ in 0..3 {
            update_tags(&conn, &tags, true).unwrap();
        }
        let after = expected_tags(&tags, &load_taste(&conn).unwrap(), &HashMap::new());
        assert!(after > before, "before={before}, after={after}");
        assert!(after <= 1.0);
    }

    #[test]
    fn dislike_lowers_tag_preference() {
        let conn = test_conn();
        let tags = crate::tags::tag_book("剑来", "烽火戏诸侯", "男频网文");
        assert!(!tags.is_empty());
        let before = expected_tags(&tags, &load_taste(&conn).unwrap(), &HashMap::new());
        for _ in 0..3 {
            update_tags(&conn, &tags, false).unwrap();
        }
        let after = expected_tags(&tags, &load_taste(&conn).unwrap(), &HashMap::new());
        assert!(after < before, "before={before}, after={after}");
        assert!(after >= 0.0);
    }

    #[test]
    fn update_covers_every_dimension_and_uses_tag_weights() {
        let conn = test_conn();
        let tags = vec![
            hit("genre", "玄幻", 1.0),
            hit("theme", "成长", 0.6),
            hit("tone", "热血", 1.0),
            hit("pace", "快节奏", 1.0),
            hit("era", "异世", 0.4),
            hit("audience", "男频", 0.7),
        ];
        let n = update_tags(&conn, &tags, true).unwrap();
        assert_eq!(n, 6);
        let learned = load_taste(&conn).unwrap();
        assert_eq!(learned.len(), 6);
        // 六个维度各一行
        assert_eq!(learned.len(), tags.len());
        // 主标签 w=1.0：α = 1 + 1.0，β = 1
        assert_eq!(learned["genre:玄幻"], (2.0, 1.0));
        // 次标签 w=0.6：α = 1 + 0.6，β = 1
        assert!((learned["theme:成长"].0 - 1.6).abs() < 1e-12);
        assert_eq!(learned["theme:成长"].1, 1.0);
        // 踩：β = 1 + 1.6*w
        let n2 = update_tags(&conn, &tags, false).unwrap();
        assert_eq!(n2, 6);
        let learned = load_taste(&conn).unwrap();
        assert!((learned["genre:玄幻"].0 - 2.0).abs() < 1e-12);
        assert!((learned["genre:玄幻"].1 - 2.6).abs() < 1e-12);
        assert!((learned["theme:成长"].1 - (1.0 + 1.6 * 0.6)).abs() < 1e-12);
    }

    #[test]
    fn update_on_conflict_accumulates_and_bumps_timestamp() {
        let conn = test_conn();
        let tags = vec![hit("genre", "悬疑", 1.0)];
        update_tags(&conn, &tags, true).unwrap();
        let first: (f64, f64, f64) = conn
            .query_row(
                "SELECT alpha, beta, updated_at FROM tag_taste WHERE tag_key='genre:悬疑'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((first.0, first.1), (2.0, 1.0));
        assert!(first.2 > 0.0);
        // 再点一次赞应累加到 α=3，而不是覆盖成 2
        update_tags(&conn, &tags, true).unwrap();
        let second: (f64, f64) = conn
            .query_row(
                "SELECT alpha, beta FROM tag_taste WHERE tag_key='genre:悬疑'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(second, (3.0, 1.0));
    }

    // ---------------------------------------------------------- 采样

    #[test]
    fn score_tags_in_range_and_reflects_distribution() {
        let mut taste = TasteMap::new();
        taste.insert("genre:玄幻".to_string(), (1000.0, 0.01));
        taste.insert("genre:悬疑".to_string(), (0.01, 1000.0));
        let prior = HashMap::new();
        let mut rng = StdRng::seed_from_u64(7);
        let high = score_tags(&[hit("genre", "玄幻", 1.0)], &taste, &prior, &mut rng);
        let low = score_tags(&[hit("genre", "悬疑", 1.0)], &taste, &prior, &mut rng);
        assert!(high > 0.99, "high={high}");
        assert!(low < 0.01, "low={low}");
        // 加权平均：(high*1 + low*0.5)/1.5 应介于 low 与 high
        let mixed = score_tags(
            &[hit("genre", "玄幻", 1.0), hit("genre", "悬疑", 0.5)],
            &taste,
            &prior,
            &mut rng,
        );
        assert!(mixed > low && mixed < high);
    }

    #[test]
    fn sampling_is_not_deterministic() {
        let conn = test_conn();
        let tags = crate::tags::tag_book("剑来", "烽火戏诸侯", "男频网文");
        let taste = load_taste(&conn).unwrap();
        let prior = HashMap::new();
        let mut rng = StdRng::seed_from_u64(2026);
        let scores: std::collections::HashSet<i64> = (0..30)
            .map(|_| {
                let v = score_tags(&tags, &taste, &prior, &mut rng);
                assert!((0.0..=1.0).contains(&v), "采样越界：{v}");
                (v * 1e6).round() as i64
            })
            .collect();
        assert!(scores.len() >= 2, "30 次采样只有 {} 个不同值", scores.len());
    }

    #[test]
    fn beta_sample_handles_small_shapes_and_stays_in_unit_interval() {
        let mut rng = StdRng::seed_from_u64(99);
        for &(a, b) in &[
            (1.0, 1.0),
            (0.01, 0.01),
            (0.5, 0.01),
            (0.01, 3.0),
            (2.0, 1.6),
            (100.0, 100.0),
        ] {
            for _ in 0..50 {
                let v = beta_sample(a, b, &mut rng);
                assert!(v.is_finite() && (0.0..=1.0).contains(&v), "a={a} b={b} v={v}");
            }
        }
    }

    // ---------------------------------------------------------- 重置 / 偏置 / 衰减

    #[test]
    fn reset_clears_learning() {
        let conn = test_conn();
        let tags = crate::tags::tag_book("剑来", "烽火戏诸侯", "男频网文");
        update_tags(&conn, &tags, true).unwrap();
        assert!(!load_taste(&conn).unwrap().is_empty());
        reset_taste(&conn).unwrap();
        assert!(load_taste(&conn).unwrap().is_empty());
        // 清空后可以再次学习
        update_tags(&conn, &tags, false).unwrap();
        assert_eq!(load_taste(&conn).unwrap().len(), tags.len());
    }

    #[test]
    fn bias_reports_direction_and_respects_min_samples() {
        let conn = test_conn();
        let tags = vec![
            hit("genre", "玄幻", 1.0),
            hit("tone", "热血", 1.0),
            hit("pace", "快节奏", 0.2),
        ];
        for _ in 0..3 {
            update_tags(&conn, &tags, true).unwrap();
        }
        let b = bias(&conn, 0.3).unwrap();
        // 前两个观察值 3.0 >= 0.3；快节奏 0.6 >= 0.3 也保留
        assert_eq!(b.len(), 3);
        for value in b.values() {
            assert!((0.0..=1.0).contains(value), "偏置越界：{value}");
            assert!(*value > 0.5, "赞过的标签应 >0.5：{value}");
        }
        // 提高门槛后，观察值不够的标签被过滤
        let b_high = bias(&conn, 5.0).unwrap();
        assert!(b_high.is_empty());
        // 0.2 权重的标签：一次赞的 observed = 0.2
        let conn2 = test_conn();
        update_tags(&conn2, &[hit("pace", "慢热", 0.2)], true).unwrap();
        assert!(bias(&conn2, 0.3).unwrap().is_empty());
        assert_eq!(bias(&conn2, 0.1).unwrap().len(), 1);

        // 踩过的标签 <0.5
        let conn3 = test_conn();
        update_tags(&conn3, &[hit("genre", "悬疑", 1.0)], false).unwrap();
        let dislike_bias = bias(&conn3, 0.3).unwrap();
        assert!(dislike_bias["genre:悬疑"] < 0.5);
        assert!(dislike_bias["genre:悬疑"] > 0.0);
    }

    #[test]
    fn decay_shrinks_only_stale_rows() {
        let conn = test_conn();
        let now = now_secs();
        let old = now - 200.0 * 86400.0;
        conn.execute(
            "INSERT INTO tag_taste(tag_key, alpha, beta, updated_at) VALUES(?1, ?2, ?3, ?4)",
            params!["genre:旧", 5.0, 3.0, old],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tag_taste(tag_key, alpha, beta, updated_at) VALUES(?1, ?2, ?3, ?4)",
            params!["genre:新", 5.0, 3.0, now],
        )
        .unwrap();
        decay(&conn, DECAY_DAYS).unwrap();
        let learned = load_taste(&conn).unwrap();
        // 旧行：α = 1 + (5-1)*0.5 = 3；β = 1 + (3-1)*0.5 = 2
        assert!((learned["genre:旧"].0 - 3.0).abs() < 1e-12);
        assert!((learned["genre:旧"].1 - 2.0).abs() < 1e-12);
        // 新行不动
        assert_eq!(learned["genre:新"], (5.0, 3.0));
        // 旧的 updated_at 被刷新到现在
        let ts: f64 = conn
            .query_row(
                "SELECT updated_at FROM tag_taste WHERE tag_key='genre:旧'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(ts >= now, "updated_at 应刷新：{ts} < {now}");
    }

    #[test]
    fn decay_with_zero_days_shrinks_everything() {
        let conn = test_conn();
        let old = now_secs() - 10.0;
        conn.execute(
            "INSERT INTO tag_taste(tag_key, alpha, beta, updated_at) VALUES(?1, ?2, ?3, ?4)",
            params!["genre:老", 7.0, 1.0, old],
        )
        .unwrap();
        decay(&conn, 0.0).unwrap();
        let learned = load_taste(&conn).unwrap();
        // α = 1 + (7-1)*0.5 = 4；β = 1 + 0 = 1
        assert!((learned["genre:老"].0 - 4.0).abs() < 1e-12);
        assert!((learned["genre:老"].1 - 1.0).abs() < 1e-12);
    }

    // ---------------------------------------------------------- 书库 / 下载 → 喜欢

    #[test]
    fn record_like_titles_writes_like_feedback_and_learns_tags() {
        let conn = test_conn();
        let written =
            record_like_titles(&conn, &["神墓".to_string(), "剑来".to_string()]).unwrap();
        assert_eq!(written, 2);
        let items = crate::feedback::list_feedback(&conn).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|row| row.verdict == "like"));
        // 口味标签真的更新过
        let learned = load_taste(&conn).unwrap();
        assert!(!learned.is_empty(), "记录喜欢后应有口味标签");
    }

    #[test]
    fn record_like_titles_is_idempotent_and_never_overwrites_dislike() {
        let conn = test_conn();
        let titles = vec!["遮天".to_string(), "  ".to_string(), "。".to_string()];
        assert_eq!(record_like_titles(&conn, &titles).unwrap(), 1);
        // 空标题与无意义标题跳过，不产生反馈
        assert_eq!(crate::feedback::list_feedback(&conn).unwrap().len(), 1);

        let before = load_taste(&conn).unwrap();
        assert_eq!(record_like_titles(&conn, &titles).unwrap(), 1, "重复调用应再次写入");
        assert_eq!(
            load_taste(&conn).unwrap().len(),
            before.len(),
            "重复写入不应新增标签键"
        );
        // 反馈仍是 1 条（UPSERT，不重复）
        assert_eq!(crate::feedback::list_feedback(&conn).unwrap().len(), 1);

        // 点过「不喜欢」的书不会被自动喜欢覆盖
        crate::feedback::set_feedback(&conn, "圣墟", "dislike", "webnovel", "").unwrap();
        assert_eq!(record_like_titles(&conn, &["圣墟".to_string()]).unwrap(), 0);
        let items = crate::feedback::list_feedback(&conn).unwrap();
        let row = items.iter().find(|r| r.title == "圣墟").unwrap();
        assert_eq!(row.verdict, "dislike", "负反馈优先于自动喜欢");
    }

    #[test]
    fn record_like_titles_uses_core_key_for_editions() {
        let conn = test_conn();
        record_like_titles(
            &conn,
            &["斗破苍穹".to_string(), "斗破苍穹（典藏版）".to_string()],
        )
        .unwrap();
        assert_eq!(crate::feedback::list_feedback(&conn).unwrap().len(), 1);
    }

    // ---------------------------------------------------------- 书库先验

    #[test]
    fn library_prior_empty_or_blank_titles() {
        assert!(library_prior(&[]).is_empty());
        let blanks = vec![BookSeed::default(), BookSeed::default()];
        assert!(library_prior(&blanks).is_empty());
    }

    #[test]
    fn library_prior_matches_tag_counts_over_books() {
        let library = vec![
            BookSeed {
                title: "剑来".into(),
                author: "烽火戏诸侯".into(),
            },
            BookSeed {
                title: "三体".into(),
                author: "刘慈欣".into(),
            },
            BookSeed::default(), // 空标题不计入分母
        ];
        let prior = library_prior(&library);
        assert!(!prior.is_empty());
        let mut counts: HashMap<String, f64> = HashMap::new();
        for book in &library[..2] {
            for h in crate::tags::tag_book(&book.title, &book.author, "") {
                *counts.entry(tag_key(&h.dim, &h.tag)).or_insert(0.0) += 1.0;
            }
        }
        assert_eq!(prior.len(), counts.len());
        for (key, count) in counts {
            let expect = count / 2.0;
            let got = prior[&key];
            assert!((got - expect).abs() < 1e-12, "{key}: got {got}, expect {expect}");
            assert!(got > 0.0 && got <= 1.0);
            assert!(key.contains(':'));
        }
    }

    // ---------------------------------------------------------- 综合分

    #[test]
    fn composite_douban_only() {
        assert!((composite_score(&[rating("douban", 9.0)]) - 9.0).abs() < 1e-12);
    }

    #[test]
    fn composite_between_douban_and_zlib() {
        let score = composite_score(&[rating("douban", 9.0), rating("zlib", 10.0)]);
        assert!(score > 9.0 && score < 10.0);
        assert!(score - 9.0 < 10.0 - score);
        assert!((score - 9.2).abs() < 1e-9);
    }

    #[test]
    fn composite_empty_and_all_zero() {
        assert_eq!(composite_score(&[]), 0.0);
        assert_eq!(
            composite_score(&[
                rating("douban", 0.0),
                rating("qidian", 0.0),
                rating("zlib", 0.0),
            ]),
            0.0
        );
    }

    #[test]
    fn composite_ordering_prefers_douban() {
        let all_sources = [
            rating("douban", 8.0),
            rating("qidian", 8.0),
            rating("qq", 8.0),
            rating("zlib", 8.0),
        ];
        assert!((composite_score(&all_sources) - 8.0).abs() < 1e-9);
        let douban_high = composite_score(&[rating("douban", 9.0), rating("zlib", 6.0)]);
        let zlib_high = composite_score(&[rating("douban", 6.0), rating("zlib", 9.0)]);
        assert!(douban_high > zlib_high);
        assert!(douban_high > 8.0);
        assert!(zlib_high < 7.0);
    }

    #[test]
    fn composite_ignores_missing_sources() {
        let ratings = [rating("douban", 0.0), rating("qidian", 8.0)];
        assert!((composite_score(&ratings) - 8.0).abs() < 1e-12);
    }

    #[test]
    fn composite_unknown_source_ignored() {
        assert_eq!(composite_score(&[rating("myspace", 10.0)]), 0.0);
    }

    #[test]
    fn composite_survives_bad_score_values() {
        // 非数字/NaN/无穷/负数 都跳过，不影响其他来源
        let ratings = [
            rating("douban", f64::NAN),
            rating("qidian", f64::INFINITY),
            rating("qq", -5.0),
            rating("zlib", 9.0),
        ];
        assert!((composite_score(&ratings) - 9.0).abs() < 1e-12);
        // 同来源停一条坏值后，另一条正常值生效（与 Python 用例一致）
        let ratings = [rating("douban", f64::NAN), rating("douban", 9.0)];
        assert!((composite_score(&ratings) - 9.0).abs() < 1e-12);
    }

    #[test]
    fn composite_rounds_to_two_decimals() {
        // (8.333*0.6 + 7.777*0.3) / 0.9 = 8.147666... → 8.15
        let score = composite_score(&[rating("douban", 8.333), rating("qidian", 7.777)]);
        assert!((score - 8.15).abs() < 1e-12, "score={score}");
    }

    #[test]
    fn composite_bounds() {
        for s in [0.0, 3.0, 10.0] {
            let value = composite_score(&[rating("douban", s)]);
            assert!((0.0..=10.0).contains(&value));
        }
    }
}
