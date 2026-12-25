//! YouTube のチャットを読む（API キー不要）。YouTube の画面と同じ内部の仕組みを使うので、
//! 仕様が変わると読めなくなることがある。
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Res<T> = Result<T, String>;

const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36";
const MAX_BODY: u64 = 8 << 20;
const SEEN_MAX: usize = 3000;
/// 接続は60分で切れる（YouTube 側）。その前に乗り換える。
pub const REFRESH: Duration = Duration::from_secs(50 * 60);
const RETRY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Comment {
    pub id: String,
    pub name: String,
    pub channel: String,
    pub text: String,
    pub owner: bool,
    /// 書かれた時刻（1970年からのマイクロ秒）。
    pub at: u64,
    /// チャンネル独自の絵文字：文の中の `:名前:` と、画像の URL（一番小さい物）
    pub pics: Vec<(String, String)>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).user_agent(AGENT).https_only(true).build()
}

fn body(r: Result<ureq::Response, ureq::Error>) -> Res<String> {
    let r = r.map_err(|e| match e {
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(t) => format!("通信の失敗: {}", t.kind()),
    })?;
    let mut raw = Vec::new();
    r.into_reader().take(MAX_BODY + 1).read_to_end(&mut raw).map_err(|e| e.to_string())?;
    if raw.len() as u64 > MAX_BODY {
        return Err("返事が大きすぎます".into());
    }
    String::from_utf8(raw).map_err(|_| "返事が UTF-8 ではありません".into())
}

fn page(agent: &ureq::Agent, url: &str) -> Res<String> {
    body(agent.get(url).set("Accept-Language", "ja,en;q=0.8").set("Cookie", "CONSENT=YES+1").call())
}

pub fn is_video_id(s: &str) -> bool {
    s.len() == 11 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Debug, PartialEq)]
pub enum Live {
    Now(String),
    Upcoming(String),
    None,
}

/// チャンネルの /live ページから、いまの配信を探す。
pub fn find_live(channel: &str) -> Res<Live> {
    let c = channel.trim().trim_end_matches('/');
    let base = if c.starts_with("https://www.youtube.com/") {
        let cut = ["/live", "/streams", "/videos", "/featured"].iter().find_map(|s| c.strip_suffix(s));
        cut.unwrap_or(c).to_string()
    } else if c.contains(['/', '?', '#']) {
        return Err("チャンネルの書き方が違います".into());
    } else if c.starts_with("UC") && c.len() == 24 {
        format!("https://www.youtube.com/channel/{c}")
    } else {
        format!("https://www.youtube.com/@{}", c.trim_start_matches('@'))
    };
    Ok(parse_live_page(&page(&agent(), &format!("{base}/live"))?))
}

fn parse_live_page(page: &str) -> Live {
    const MARK: &str = r#"<link rel="canonical" href="https://www.youtube.com/watch?v="#;
    let id = page.find(MARK).and_then(|i| page.get(i + MARK.len()..i + MARK.len() + 11)).filter(|s| is_video_id(s));
    match id {
        Some(id) if page.contains(r#""isLiveNow":true"#) => Live::Now(id.into()),
        Some(id) if page.contains(r#""isUpcoming":true"#) || page.contains(r#""upcomingEventData""#) => Live::Upcoming(id.into()),
        _ => Live::None,
    }
}

/// `mark` のすぐ後にある JSON を1つ読む。
fn json_after(page: &str, mark: &str) -> Option<Value> {
    let rest = &page[page.find(mark)? + mark.len()..];
    serde_json::Deserializer::from_str(rest).into_iter::<Value>().next()?.ok()
}

/// 1本の接続。
pub struct Chat {
    agent: ureq::Agent,
    key: String,
    context: Value,
    next: String,
    wait: Duration,
}

impl Chat {
    pub fn open(video: &str) -> Res<Self> {
        if !is_video_id(video) {
            return Err("動画 ID の形が違います".into());
        }
        let agent = agent();
        let html = page(&agent, &format!("https://www.youtube.com/live_chat?is_popout=1&v={video}"))?;
        let key = json_after(&html, r#""INNERTUBE_API_KEY":"#).and_then(|v| v.as_str().map(String::from)).ok_or("鍵が見つかりません")?;
        let context = json_after(&html, r#""INNERTUBE_CONTEXT":"#).ok_or("接続の情報が見つかりません")?;
        let data = json_after(&html, r#"window["ytInitialData"] = "#).ok_or("チャットの情報が見つかりません")?;
        let chat = &data["contents"]["liveChatRenderer"];
        if chat["isReplay"] == true {
            return Err("配信は終わっています（録画のチャット）".into());
        }
        // 2つ目が「すべてのチャット」、1つ目は「上位のチャット」
        let views = &chat["header"]["liveChatHeaderRenderer"]["viewSelector"]["sortFilterSubMenuRenderer"]["subMenuItems"];
        let next = views[1]["continuation"]["reloadContinuationData"]["continuation"].as_str().ok_or("チャットがありません")?;
        Ok(Self { agent, key, context, next: next.into(), wait: Duration::ZERO })
    }

    /// 次に読むまで空ける時間（相手が決める）。
    pub fn wait(&self) -> Duration {
        self.wait
    }

    /// 届いた分を読む。配信が終わっていたら None。
    pub fn read(&mut self) -> Res<Option<Vec<Comment>>> {
        let url = format!("https://www.youtube.com/youtubei/v1/live_chat/get_live_chat?key={}&prettyPrint=false", self.key);
        let ask = json!({"context": self.context, "continuation": self.next}).to_string();
        let raw = body(self.agent.post(&url).set("Content-Type", "application/json").send_string(&ask))?;
        let data: Value = serde_json::from_str(&raw).map_err(|_| "返事が JSON ではありません")?;
        let chat = &data["continuationContents"]["liveChatContinuation"];
        let next = ["invalidationContinuationData", "timedContinuationData", "reloadContinuationData"]
            .iter().map(|k| &chat["continuations"][0][k]).find(|v| v.is_object());
        let Some(next) = next else { return Ok(None) };
        self.next = next["continuation"].as_str().ok_or("続きの印がありません")?.into();
        self.wait = Duration::from_millis(next["timeoutMs"].as_u64().unwrap_or(5000).clamp(1000, 3000));
        Ok(Some(chat["actions"].as_array().into_iter().flatten().filter_map(comment).collect()))
    }
}

/// 絵文字の画像の URL。大きさの違う物があれば、一番小さい物を使う。
fn thumb(emoji: &Value) -> Option<String> {
    emoji["image"]["thumbnails"].as_array()?.iter()
        .min_by_key(|t| t["width"].as_u64().unwrap_or(u64::MAX))
        .and_then(|t| t["url"].as_str())
        .map(String::from)
}

/// 文を作る。チャンネル独自の絵文字は `:名前:` の字にして、その画像の URL を `pics` に足す。
fn runs(v: &Value, pics: &mut Vec<(String, String)>) -> String {
    if let Some(s) = v["simpleText"].as_str() {
        return s.into();
    }
    v["runs"].as_array().into_iter().flatten()
        .filter_map(|r| {
            // ふつうの絵文字は emojiId がその字そのもの。チャンネル独自の絵文字は長い番号なので :名前: にする
            if let Some(text) = r["text"].as_str() {
                return Some(text.to_string());
            }
            if let Some(id) = r["emoji"]["emojiId"].as_str().filter(|id| id.chars().count() <= 8) {
                return Some(id.to_string());
            }
            let label = r["emoji"]["shortcuts"][0].as_str().or(r["emoji"]["emojiId"].as_str())?;
            if let Some(url) = thumb(&r["emoji"]) {
                pics.push((label.to_string(), url));
            }
            Some(label.to_string())
        })
        .collect()
}

fn comment(action: &Value) -> Option<Comment> {
    let (kind, r) = action["addChatItemAction"]["item"].as_object()?.iter().next()?;
    let mut pics = Vec::new();
    let text = match kind.as_str() {
        "liveChatTextMessageRenderer" | "liveChatPaidMessageRenderer" => runs(&r["message"], &mut pics),
        "liveChatPaidStickerRenderer" => String::new(),
        "liveChatMembershipItemRenderer" => runs(&r["headerSubtext"], &mut pics),
        _ => return None,
    };
    let owner = r["authorBadges"].as_array().into_iter().flatten()
        .any(|b| b["liveChatAuthorBadgeRenderer"]["icon"]["iconType"] == "OWNER");
    Some(Comment {
        id: r["id"].as_str()?.into(),
        name: runs(&r["authorName"], &mut Vec::new()),
        channel: r["authorExternalChannelId"].as_str().unwrap_or("").into(),
        text,
        owner,
        at: r["timestampUsec"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
        pics,
    })
}

/// 受け取った番号。乗り換えやつなぎ直しで、同じコメントを二重に渡さない。
#[derive(Default)]
struct Seen {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl Seen {
    fn is_new(&mut self, id: &str) -> bool {
        if !self.set.insert(id.into()) {
            return false;
        }
        self.order.push_back(id.into());
        if self.order.len() > SEEN_MAX {
            self.set.remove(&self.order.pop_front().expect("いま入れた"));
        }
        true
    }
}

/// 1つの配信を読み続ける。つないだ直後は、YouTube が少し前のコメントもまとめて返す。
/// 初めてつないだ時刻より前の物は捨て、後の物は切れ目の埋め合わせに使う。
pub struct Watcher {
    video: String,
    since: u64,
    seen: Seen,
    refresh: Duration,
}

impl Watcher {
    pub fn new(video: &str, refresh: Duration) -> Self {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
        Self { video: video.into(), since, seen: Seen::default(), refresh }
    }

    fn pump(&mut self, chat: &mut Chat, out: &mut impl FnMut(Comment)) -> Res<bool> {
        let Some(list) = chat.read()? else { return Ok(false) };
        for c in list {
            if (c.at == 0 || c.at >= self.since) && self.seen.is_new(&c.id) {
                // 絵文字の画像は、文より先に取っておく（取れれば最初から絵で出る）
                c.pics.iter().for_each(|(_, url)| crate::pic::prefetch(url));
                out(c);
            }
        }
        Ok(true)
    }

    /// 配信が終わったら Ok、読めなくなったら Err。Err の後にもう一度呼べば、続きから埋め合わせる。
    /// `keep_going` は約0.2秒ごとに確かめる。
    pub fn run(&mut self, mut keep_going: impl FnMut() -> bool, mut out: impl FnMut(Comment), mut log: impl FnMut(&str)) -> Res<()> {
        let mut chat = Chat::open(&self.video)?;
        let mut due = Instant::now() + self.refresh;
        let mut misses = 0;
        loop {
            match self.pump(&mut chat, &mut out) {
                Ok(true) => misses = 0,
                Ok(false) => return Ok(()),
                Err(e) if misses < 3 => {
                    misses += 1;
                    chat.wait = Duration::from_secs(2);
                    log(&format!("読めませんでした（もう一度試します）: {e}"));
                }
                Err(e) => return Err(e),
            }
            if Instant::now() >= due {
                // 新しい方が読めてから古い方をやめる
                let fresh = Chat::open(&self.video).and_then(|mut new| Ok(self.pump(&mut new, &mut out)?.then_some(new)));
                match fresh {
                    Ok(Some(new)) => {
                        let _ = self.pump(&mut chat, &mut out);
                        chat = new;
                        due = Instant::now() + self.refresh;
                        log("接続を新しくしました");
                    }
                    Ok(None) => return Ok(()),
                    Err(e) => {
                        due = Instant::now() + RETRY;
                        log(&format!("接続を新しくできません（今の接続で続けます）: {e}"));
                    }
                }
            }
            let until = Instant::now() + chat.wait();
            while Instant::now() < until {
                if !keep_going() {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_fields() {
        let a = json!({"addChatItemAction": {"item": {"liveChatTextMessageRenderer": {
            "id": "x", "timestampUsec": "5", "authorName": {"simpleText": "名前"}, "authorExternalChannelId": "UC1",
            "message": {"runs": [{"text": "草"}, {"emoji": {"emojiId": "😀", "shortcuts": [":grin:"]}}]},
            "authorBadges": [{"liveChatAuthorBadgeRenderer": {"icon": {"iconType": "OWNER"}}}]}}}});
        let c = comment(&a).unwrap();
        assert_eq!((c.text.as_str(), c.owner, c.at, c.name.as_str()), ("草😀", true, 5, "名前"));
        assert!(comment(&json!({"removeChatItemAction": {}})).is_none());
    }

    #[test]
    fn custom_emoji_keeps_smallest_image() {
        let a = json!({"addChatItemAction": {"item": {"liveChatTextMessageRenderer": {
            "id": "y", "timestampUsec": "7", "authorName": {"simpleText": "名前"},
            "message": {"runs": [{"text": "やあ"}, {"emoji": {"emojiId": "UCabcdefghijklmnop", "shortcuts": [":_neko:"],
                "image": {"thumbnails": [{"url": "https://yt3.ggpht.com/big", "width": 48}, {"url": "https://yt3.ggpht.com/small", "width": 24}]}}}]}}}}});
        let c = comment(&a).unwrap();
        assert_eq!(c.text, "やあ:_neko:");
        assert_eq!(c.pics, vec![(":_neko:".to_string(), "https://yt3.ggpht.com/small".to_string())]);
    }

    #[test]
    fn seen_is_bounded() {
        let mut s = Seen::default();
        assert!(s.is_new("a") && !s.is_new("a"));
        (0..SEEN_MAX).for_each(|i| assert!(s.is_new(&i.to_string())));
        assert_eq!(s.set.len(), SEEN_MAX);
        assert!(s.is_new("a"));
    }

    #[test]
    fn live_page() {
        let link = r#"<link rel="canonical" href="https://www.youtube.com/watch?v=abcdefghijk">"#;
        assert_eq!(parse_live_page(&format!(r#"{link}"isLiveNow":true"#)), Live::Now("abcdefghijk".into()));
        assert_eq!(parse_live_page(link), Live::None);
    }
}
