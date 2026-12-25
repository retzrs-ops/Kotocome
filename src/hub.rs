//! まとめ役。コメントを1か所で受け、表示・一覧・読み上げの3つのソースに配る。
//! 受信は1本だけなので、ソースをいくつ置いても YouTube へのつなぎは増えない。
use crate::chat::{self, Comment, Live};
use crate::obs;
use crate::speak::Shared;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const KEEP_COMMENTS: usize = 100;
const KEEP_PEOPLE: usize = 2000;
/// 最後のコメントからこれだけ空いたら、次のコメントで一覧を新しくする（次の配信の分になる）。
const RESET_AFTER: Duration = Duration::from_secs(4 * 3600);

const HINT: &str = "YouTube のチャンネル（@名前）か配信の URL を、ソースの設定に入れてください";

pub struct Entry {
    pub comment: Comment,
    pub got: Instant,
}

pub struct Person {
    pub name: String,
    pub count: u32,
    pub owner: bool,
}

#[derive(Default)]
pub struct State {
    pub comments: VecDeque<Entry>,
    pub people: Vec<Person>,
    index: HashMap<String, usize>,
    last: Option<Instant>,
    pub status: String,
    pub target: String,
    users: usize,
    /// 読み上げのソース。読むのは最後に作られた1つだけ。
    speakers: Vec<Arc<Shared>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
/// 中身が変わるたびに増える。ソースはこれを見て描き直す。
pub static VERSION: AtomicU64 = AtomicU64::new(1);
/// 受信の世代。増やすと、古い受信スレッドは自分でやめる。
static GENERATION: AtomicU64 = AtomicU64::new(0);
static DEMO: AtomicBool = AtomicBool::new(false);

pub fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn changed() {
    VERSION.fetch_add(1, Ordering::Relaxed);
}

fn set_status(text: &str) {
    let mut st = state();
    if st.status != text {
        st.status = text.into();
        drop(st);
        obs::info(text);
        changed();
    }
}

/// コメントを1つ受け取る。
pub fn push(comment: Comment) {
    let mut st = state();
    let now = Instant::now();
    if st.last.is_some_and(|t| now.duration_since(t) > RESET_AFTER) {
        st.people.clear();
        st.index.clear();
    }
    st.last = Some(now);
    let key = if comment.channel.is_empty() { comment.name.clone() } else { comment.channel.clone() };
    match st.index.get(&key).copied() {
        Some(i) => {
            st.people[i].count += 1;
            st.people[i].name = comment.name.clone();
        }
        None if st.people.len() < KEEP_PEOPLE => {
            let at = st.people.len();
            st.index.insert(key, at);
            st.people.push(Person { name: comment.name.clone(), count: 1, owner: comment.owner });
        }
        None => {}
    }
    if let Some(speaker) = st.speakers.last() {
        speaker.say(&comment);
    }
    st.comments.push_back(Entry { comment, got: now });
    if st.comments.len() > KEEP_COMMENTS {
        st.comments.pop_front();
    }
    drop(st);
    changed();
}

pub fn test_comment() {
    let n = VERSION.load(Ordering::Relaxed);
    const LINES: [&str; 4] = ["テストのコメントです。", "こんばんは！今日も配信ありがとう :ねこ:", "草www 😀", "長めのコメントを書くと、こんなふうに折り返して表示されます。読み上げは途中で切ります。"];
    push(Comment {
        id: format!("test-{n}"),
        name: format!("テストさん{}", n % 3 + 1),
        channel: format!("test-{}", n % 3),
        text: LINES[(n % 4) as usize].into(),
        owner: false,
        at: 0,
        pics: vec![],
    });
}

pub fn clear_people() {
    let mut st = state();
    st.people.clear();
    st.index.clear();
    drop(st);
    changed();
}

pub fn clear_comments() {
    state().comments.clear();
    changed();
}

pub fn add_speaker(speaker: Arc<Shared>) {
    state().speakers.push(speaker);
}

/// 自分だけを外す。ほかの読み上げのソースが残っていれば、そちらが読む。
pub fn drop_speaker(me: &Arc<Shared>) {
    state().speakers.retain(|s| !Arc::ptr_eq(s, me));
}

/// ソースが1つ増えた。
pub fn attach() {
    let mut st = state();
    st.users += 1;
    let first = st.users == 1;
    if first && st.status.is_empty() {
        st.status = HINT.into();
    }
    drop(st);
    if first && std::env::var_os("KOTOCOME_DEMO").is_some() && !DEMO.swap(true, Ordering::Relaxed) {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_millis(2500));
            if state().users > 0 {
                test_comment();
            }
        });
    }
}

/// ソースが1つ減った。最後の1つなら受信をやめて空にする。
pub fn detach() {
    let mut st = state();
    st.users = st.users.saturating_sub(1);
    if st.users == 0 {
        GENERATION.fetch_add(1, Ordering::Relaxed);
        let speakers = std::mem::take(&mut st.speakers);
        *st = State { speakers, ..Default::default() };
    }
}

pub fn stop() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// 3つのソースで「配信の場所」を同じにする。`mine` はこのソースの設定、`prev` は前に見た値。
/// 返すのは、このソースの設定に書き戻す値（変えなくてよければ None）。
pub fn sync_target(mine: &str, prev: &mut Option<String>) -> Option<String> {
    let mine = mine.trim();
    let mut st = state();
    let edited = match prev {
        None => st.target.is_empty() && !mine.is_empty(),
        Some(p) => p != mine,
    };
    if edited {
        *prev = Some(mine.into());
        if st.target != mine {
            st.target = mine.into();
            drop(st);
            start(mine);
        }
        return None;
    }
    *prev = Some(st.target.clone());
    (st.target != mine).then(|| st.target.clone())
}

#[derive(Debug, PartialEq)]
enum Target {
    Video(String),
    Channel(String),
}

fn video_after(text: &str, mark: &str) -> Option<String> {
    let rest = &text[text.find(mark)? + mark.len()..];
    let id: String = rest.chars().take(11).collect();
    chat::is_video_id(&id).then_some(id)
}

fn parse_target(text: &str) -> Option<Target> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if chat::is_video_id(text) && !text.starts_with('@') {
        return Some(Target::Video(text.into()));
    }
    for mark in ["watch?v=", "youtu.be/", "/live/", "/video/", "live_chat?v=", "&v="] {
        if let Some(id) = video_after(text, mark) {
            return Some(Target::Video(id));
        }
    }
    let bare = ["https://", "http://", "www.", "m."].iter().fold(text, |t, p| t.strip_prefix(p).unwrap_or(t));
    let Some(path) = bare.strip_prefix("youtube.com/") else {
        return Some(Target::Channel(text.into()));
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    match (parts.next(), parts.next()) {
        (Some(handle), _) if handle.starts_with('@') => Some(Target::Channel(handle.into())),
        (Some("channel"), Some(id)) => Some(Target::Channel(id.into())),
        (Some(_), _) => Some(Target::Channel(format!("https://www.youtube.com/{}", path.trim_end_matches('/')))),
        _ => None,
    }
}

fn start(text: &str) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    match parse_target(text) {
        Some(target) => {
            std::thread::spawn(move || watch(generation, target));
        }
        None if text.is_empty() => set_status(HINT),
        None => set_status("配信の場所の書き方が分かりません（@名前 か 配信の URL）"),
    }
}

fn watch(generation: u64, target: Target) {
    let alive = || GENERATION.load(Ordering::Relaxed) == generation;
    let nap = |seconds: u32| {
        for _ in 0..seconds * 5 {
            if !alive() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        true
    };
    let status = |text: &str| {
        if alive() {
            set_status(text)
        }
    };
    while alive() {
        let video = match &target {
            Target::Video(id) => id.clone(),
            Target::Channel(channel) => {
                status("配信を探しています…");
                match chat::find_live(channel) {
                    Ok(Live::Now(id) | Live::Upcoming(id)) => id,
                    Ok(Live::None) => {
                        status("配信が始まるのを待っています（1分ごとに確かめます）");
                        nap(60);
                        continue;
                    }
                    Err(e) => {
                        status(&format!("配信を探せません: {e}"));
                        nap(60);
                        continue;
                    }
                }
            }
        };
        let mut watcher = chat::Watcher::new(&video, chat::REFRESH);
        for _ in 0..5 {
            status(&format!("コメントを受信中（{video}）"));
            match watcher.run(alive, push, |line| obs::info(line)) {
                Ok(()) => break,
                Err(e) => {
                    status(&format!("コメントを読めません: {e}"));
                    if !nap(10) {
                        return;
                    }
                }
            }
        }
        if !alive() {
            return;
        }
        status("配信は終わったようです（1分後にもう一度探します）");
        nap(60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let video = |s: &str| Some(Target::Video(s.into()));
        let channel = |s: &str| Some(Target::Channel(s.into()));
        assert_eq!(parse_target("abcdefghijk"), video("abcdefghijk"));
        assert_eq!(parse_target("https://www.youtube.com/watch?v=abcdefghijk&t=1"), video("abcdefghijk"));
        assert_eq!(parse_target("https://youtu.be/abcdefghijk"), video("abcdefghijk"));
        assert_eq!(parse_target("https://youtube.com/live/abcdefghijk?feature=share"), video("abcdefghijk"));
        assert_eq!(parse_target("@example"), channel("@example"));
        assert_eq!(parse_target("https://www.youtube.com/@example/live"), channel("@example"));
        assert_eq!(parse_target("youtube.com/channel/UC0123456789abcdefghijkl"), channel("UC0123456789abcdefghijkl"));
        assert_eq!(parse_target("  "), None);
    }

    #[test]
    fn target_is_shared() {
        // 設定が空のソースは、ほかのソースの値をもらう
        let mut prev = None;
        assert_eq!(sync_target("", &mut prev), None);
        state().target = "@a".into();
        let mut other = None;
        assert_eq!(sync_target("", &mut other), Some("@a".into()));
        assert_eq!(sync_target("@a", &mut other), None);
        state().target.clear();
    }
}
