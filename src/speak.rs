//! 音声のソース：コメントを chibi-tts の声で読み上げ、OBS の音として出す。
//! 声のモデルは、最初に読む物が来た時に読み込む（読まない間はメモリを使わない）。
use crate::chat::Comment;
use crate::hub;
use crate::abi::KindApi;
use crate::obs::{self, Data, Prop, Props, Source, SourceAudio};
use crate::view::common_properties;
use crate::voice::{tts, yomi};
use crate::words;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 読むのを待つ文の数。あふれたら古い方を捨てる（遅れて読み続けるより、新しい物を読む）。
const MAX_JOBS: usize = 8;
const MAX_CLIPS: usize = 3;
const CHUNK: usize = 1024;

struct Settings {
    voice: String,
    read_name: bool,
    skip_owner: bool,
    max_chars: usize,
    volume: f32,
}

pub struct Shared {
    stop: AtomicBool,
    told_skip: AtomicBool,
    told_read: AtomicBool,
    monitor: AtomicI32,
    settings: Mutex<Settings>,
    jobs: Mutex<VecDeque<(String, String)>>,
    jobs_ready: Condvar,
    clips: Mutex<VecDeque<Vec<f32>>>,
    clips_ready: Condvar,
}

/// いま生きている読み上げ。設定画面のボタンは、ソースの番地でここから探す
/// （画面を開いたまま中身が入れ替わっても、消えた物には触らない）。
static ALIVE: Mutex<Vec<(usize, Arc<Shared>)>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// コメントを読む列に入れる。
    pub fn say(&self, comment: &Comment) {
        let s = lock(&self.settings);
        if comment.owner && s.skip_owner {
            if !self.told_skip.swap(true, Ordering::Relaxed) {
                obs::info("配信者本人のコメントは読みません（読み上げの設定で変えられます）");
            }
            return;
        }
        let body = words::clean(&comment.text, s.max_chars);
        if body.is_empty() {
            return;
        }
        let name = words::clean(comment.name.trim_start_matches('@'), 20);
        let line = if s.read_name && !name.is_empty() { format!("{name}さん。{body}") } else { body };
        let voice = s.voice.clone();
        drop(s);
        if !self.told_read.swap(true, Ordering::Relaxed) {
            obs::info("コメントの読み上げを始めました");
        }
        self.say_text(line, voice);
    }

    fn say_text(&self, line: String, voice: String) {
        let mut jobs = lock(&self.jobs);
        if jobs.len() >= MAX_JOBS {
            jobs.pop_front();
        }
        jobs.push_back((line, voice));
        self.jobs_ready.notify_one();
    }

    /// 次の物を待つ。止める時は None。
    fn next<T>(&self, queue: &Mutex<VecDeque<T>>, ready: &Condvar) -> Option<T> {
        let mut q = lock(queue);
        loop {
            if self.stopped() {
                return None;
            }
            if let Some(item) = q.pop_front() {
                return Some(item);
            }
            q = ready.wait_timeout(q, Duration::from_millis(300)).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

fn synth(shared: Arc<Shared>) {
    let mut model: Option<(tts::Tts, yomi::Reader)> = None;
    let mut broken = false;
    while let Some((line, voice)) = shared.next(&shared.jobs, &shared.jobs_ready) {
        if broken {
            continue;
        }
        if model.is_none() {
            let begin = Instant::now();
            let loaded = crate::data_dir().ok_or_else(|| "声のデータの場所が分かりません".to_string()).and_then(|dir| {
                Ok((tts::Tts::load(&dir.join("voices").join("gh_v1"))?, yomi::Reader::load(&dir.join("yomi"))?))
            });
            match loaded {
                Ok(m) => {
                    obs::info(&format!("声を読み込みました（{:.0}ms）", begin.elapsed().as_secs_f64() * 1e3));
                    model = Some(m);
                }
                Err(e) => {
                    obs::warn(&format!("声を読み込めません。読み上げは止まります: {e}"));
                    broken = true;
                    continue;
                }
            }
        }
        let (tts, reader) = model.as_ref().expect("いま読み込んだ");
        let index = tts.voice(&voice).or_else(|| tts.voice("g")).unwrap_or(0);
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tts.speak(reader, &line, index)));
        let mut wave = match made {
            Ok(Ok(wave)) if !wave.is_empty() => wave,
            Ok(Ok(_)) => continue,
            Ok(Err(e)) => {
                obs::warn(&format!("読めませんでした: {e}"));
                continue;
            }
            Err(_) => {
                obs::warn("読み上げの中で失敗しました（次から続けます）");
                continue;
            }
        };
        let volume = lock(&shared.settings).volume;
        wave.iter_mut().for_each(|v| *v = (*v * volume).clamp(-1.0, 1.0));
        // 再生が追いつくまで待つ
        loop {
            if shared.stopped() {
                return;
            }
            let mut clips = lock(&shared.clips);
            if clips.len() < MAX_CLIPS {
                clips.push_back(wave);
                shared.clips_ready.notify_one();
                break;
            }
            drop(clips);
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// `source` は OBS のソース。このスレッドは、ソースが消える前に必ず止めて待つ。
fn play(shared: Arc<Shared>, source: usize) {
    let source = source as *mut Source;
    // 作られた直後は OBS 側の用意が終わっていないので、少し待ってから聞こえ方を決める
    for _ in 0..5 {
        if shared.stopped() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    unsafe { obs::obs_source_set_monitoring_type(source, shared.monitor.load(Ordering::Relaxed)) };
    while let Some(clip) = shared.next(&shared.clips, &shared.clips_ready) {
        let start = unsafe { obs::os_gettime_ns() };
        let begin = Instant::now();
        let mut sent = 0usize;
        for chunk in clip.chunks(CHUNK) {
            if shared.stopped() {
                return;
            }
            let mut data = [std::ptr::null(); 8];
            data[0] = chunk.as_ptr() as *const u8;
            let audio = SourceAudio {
                data,
                frames: chunk.len() as u32,
                speakers: obs::SPEAKERS_MONO,
                format: obs::AUDIO_FORMAT_FLOAT,
                samples_per_sec: tts::RATE,
                timestamp: start + sent as u64 * 1_000_000_000 / tts::RATE as u64,
            };
            unsafe { obs::obs_source_output_audio(source, &audio) };
            sent += chunk.len();
            // 実際の時間より少しだけ先まで渡しておく
            let ahead = Duration::from_secs_f64(sent as f64 / tts::RATE as f64);
            let wait = ahead.saturating_sub(begin.elapsed() + Duration::from_millis(80));
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
        std::thread::sleep(Duration::from_millis(350));
    }
}

struct Speaker {
    shared: Arc<Shared>,
    source: *mut Source,
    threads: Vec<JoinHandle<()>>,
    prev_target: Mutex<Option<String>>,
}

impl Speaker {
    unsafe fn read(&self, settings: *mut Data, apply_monitor: bool) {
        {
            let mut s = lock(&self.shared.settings);
            s.voice = obs::string(settings, c"voice");
            s.read_name = obs::flag(settings, c"read_name");
            s.skip_owner = obs::flag(settings, c"skip_owner");
            s.max_chars = obs::int(settings, c"max_chars").clamp(5, 300) as usize;
            s.volume = obs::int(settings, c"volume").clamp(0, 200) as f32 / 100.0;
        }
        let monitor = obs::int(settings, c"monitor").clamp(0, 2) as i32;
        self.shared.monitor.store(monitor, Ordering::Relaxed);
        if apply_monitor {
            obs::obs_source_set_monitoring_type(self.source, monitor);
        }
        if let Some(target) = hub::sync_target(&obs::string(settings, c"target"), &mut lock(&self.prev_target)) {
            obs::set_string(settings, c"target", &target);
        }
    }
}

unsafe extern "C" fn create(settings: *mut Data, source: *mut Source) -> *mut c_void {
    obs::guard(std::ptr::null_mut(), || {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            told_skip: AtomicBool::new(false),
            told_read: AtomicBool::new(false),
            monitor: AtomicI32::new(2),
            settings: Mutex::new(Settings { voice: "g".into(), read_name: true, skip_owner: false, max_chars: 60, volume: 1.0 }),
            jobs: Default::default(),
            jobs_ready: Condvar::new(),
            clips: Default::default(),
            clips_ready: Condvar::new(),
        });
        let mut speaker = Box::new(Speaker { shared: shared.clone(), source, threads: vec![], prev_target: Mutex::new(None) });
        hub::attach();
        speaker.read(settings, false);
        let (a, b, at) = (shared.clone(), shared.clone(), source as usize);
        speaker.threads.push(std::thread::spawn(move || synth(a)));
        speaker.threads.push(std::thread::spawn(move || play(b, at)));
        lock(&ALIVE).push((source as usize, shared.clone()));
        hub::add_speaker(shared);
        Box::into_raw(speaker) as *mut c_void
    })
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let mut speaker = Box::from_raw(data as *mut Speaker);
    hub::drop_speaker(&speaker.shared);
    lock(&ALIVE).retain(|(_, s)| !Arc::ptr_eq(s, &speaker.shared));
    speaker.shared.stop.store(true, Ordering::Relaxed);
    speaker.shared.jobs_ready.notify_all();
    speaker.shared.clips_ready.notify_all();
    for t in speaker.threads.drain(..) {
        let _ = t.join();
    }
    drop(speaker);
    hub::detach();
}

unsafe extern "C" fn update(data: *mut c_void, settings: *mut Data) {
    obs::guard((), || (*(data as *const Speaker)).read(settings, true))
}

unsafe extern "C" fn defaults(settings: *mut Data) {
    obs::obs_data_set_default_string(settings, c"target".as_ptr(), c"".as_ptr());
    obs::obs_data_set_default_string(settings, c"voice".as_ptr(), c"g".as_ptr());
    obs::obs_data_set_default_bool(settings, c"read_name".as_ptr(), true);
    obs::obs_data_set_default_bool(settings, c"skip_owner".as_ptr(), false);
    obs::obs_data_set_default_int(settings, c"max_chars".as_ptr(), 60);
    obs::obs_data_set_default_int(settings, c"volume".as_ptr(), 100);
    obs::obs_data_set_default_int(settings, c"monitor".as_ptr(), 2);
}

unsafe extern "C" fn on_test(_: *mut Props, _: *mut Prop, data: *mut c_void) -> bool {
    obs::guard((), || {
        let found = lock(&ALIVE).iter().find(|(source, _)| *source == data as usize).map(|(_, s)| s.clone());
        if let Some(shared) = found {
            let voice = lock(&shared.settings).voice.clone();
            shared.say_text("テストです。コメントをこの声で読み上げます。".into(), voice);
        }
    });
    false
}

unsafe extern "C" fn properties(data: *mut c_void) -> *mut Props {
    let source = if data.is_null() { std::ptr::null_mut() } else { (*(data as *const Speaker)).source };
    let p = common_properties(source);
    let list = obs::obs_properties_add_list(p, c"voice".as_ptr(), c"声".as_ptr(), obs::COMBO_TYPE_LIST, obs::COMBO_FORMAT_STRING);
    obs::obs_property_list_add_string(list, c"声 g".as_ptr(), c"g".as_ptr());
    obs::obs_property_list_add_string(list, c"声 gh".as_ptr(), c"gh".as_ptr());
    obs::obs_properties_add_int(p, c"volume".as_ptr(), c"声の大きさ（％）".as_ptr(), 0, 200, 5);
    let list = obs::obs_properties_add_list(p, c"monitor".as_ptr(), c"聞こえ方".as_ptr(), obs::COMBO_TYPE_LIST, obs::COMBO_FORMAT_INT);
    obs::obs_property_list_add_int(list, c"配信にも自分にも流す".as_ptr(), 2);
    obs::obs_property_list_add_int(list, c"配信だけに流す（自分には聞こえない）".as_ptr(), 0);
    obs::obs_property_list_add_int(list, c"自分だけに聞こえる（配信には流さない）".as_ptr(), 1);
    obs::obs_properties_add_bool(p, c"read_name".as_ptr(), c"名前も読む".as_ptr());
    obs::obs_properties_add_bool(p, c"skip_owner".as_ptr(), c"配信者本人のコメントは読まない".as_ptr());
    obs::obs_properties_add_int(p, c"max_chars".as_ptr(), c"読む長さ（文字数。超えた分は「以下略」）".as_ptr(), 5, 300, 5);
    obs::obs_properties_add_button2(p, c"test".as_ptr(), c"テストの声を出す".as_ptr(), on_test, source as *mut c_void);
    p
}

/// 入口に渡す呼び出し先（読み上げ）。
pub fn kind() -> KindApi {
    use std::mem::transmute;
    unsafe {
        KindApi {
            create: transmute(create as unsafe extern "C" fn(*mut Data, *mut Source) -> *mut c_void),
            destroy,
            width: None,
            height: None,
            defaults: transmute(defaults as unsafe extern "C" fn(*mut Data)),
            properties: transmute(properties as unsafe extern "C" fn(*mut c_void) -> *mut Props),
            update: transmute(update as unsafe extern "C" fn(*mut c_void, *mut Data)),
            tick: None,
            render: None,
        }
    }
}
