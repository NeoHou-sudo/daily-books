//! TtsManager 状态机集成测试（全部基于 MockBackend，不发声、不依赖平台组件）。

use dailybooks_tts::{
    AutoNextCallback, BackendPref, MockBackend, SpeakOptions, TtsBackend, TtsItem, TtsManager,
    TtsState, UnavailableBackend,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

fn wait_until<F: FnMut() -> bool>(timeout: Duration, mut cond: F) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn item(idx: i64, title: &str, text: &str) -> TtsItem {
    TtsItem::new(idx, title, text)
}

fn manager_with(mock: &Arc<MockBackend>) -> TtsManager {
    let backend: Arc<dyn TtsBackend> = mock.clone();
    TtsManager::with_backend(backend)
}

#[test]
fn plays_queue_in_order_and_reports_status() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(60)));
    let mgr = manager_with(&mock);
    mgr.set_current_book(Some("book-1".to_string()));
    let long_text: String = "长".repeat(100);
    let items = vec![
        item(1, "第一章", &long_text),
        item(2, "第二章", "第二章正文"),
        item(3, "第三章", "第三章正文"),
    ];
    mgr.speak_queue(items, SpeakOptions::default(), None).unwrap();

    assert!(
        wait_until(Duration::from_secs(2), || mock.spoken().len() == 1),
        "应开始朗读第一条"
    );
    let st = mgr.status();
    assert_eq!(st.state, TtsState::Speaking);
    assert_eq!(st.book_id.as_deref(), Some("book-1"));
    assert_eq!(st.chapter_index, Some(1));
    assert_eq!(st.chapter_title.as_deref(), Some("第一章"));
    assert_eq!(st.index, 0);
    assert_eq!(st.total, 3);
    assert!(st.started_at.is_some());
    let snippet = st.text_snippet.expect("应有文本片段");
    assert_eq!(snippet.chars().count(), 61, "60 字 + 省略号");
    assert!(snippet.ends_with('…'));

    assert!(wait_until(Duration::from_secs(4), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(
        mock.completed(),
        vec![long_text.as_str(), "第二章正文", "第三章正文"]
    );
    assert_eq!(mock.received_options().len(), 3);

    let idle = mgr.status();
    assert_eq!(idle.state, TtsState::Idle);
    assert_eq!(idle.chapter_index, None);
    assert_eq!(idle.chapter_title, None);
    assert_eq!(idle.text_snippet, None);
    assert_eq!(idle.started_at, None);
    assert_eq!(idle.index, 0);
    assert_eq!(idle.total, 0);
    // 书 id 保留（播放器可继续显示当前书）
    assert_eq!(idle.book_id.as_deref(), Some("book-1"));
}

#[test]
fn manager_is_send_sync_clone() {
    fn assert_send_sync_clone<T: Send + Sync + Clone + 'static>() {}
    assert_send_sync_clone::<TtsManager>();
    assert_send_sync_clone::<Arc<TtsManager>>();
}

#[test]
fn empty_queue_stops_and_stays_idle() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(20)));
    let mgr = manager_with(&mock);
    mgr.speak_queue(vec![], SpeakOptions::default(), None).unwrap();
    assert_eq!(mgr.status().state, TtsState::Idle);
    assert_eq!(mgr.status().total, 0);
    assert!(mock.spoken().is_empty());
}

#[test]
fn auto_next_appends_chapters_until_callback_returns_none() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(15)));
    let mgr = manager_with(&mock);
    let calls = Arc::new(Mutex::new(Vec::<i64>::new()));
    let calls2 = calls.clone();
    let cb: AutoNextCallback = Arc::new(move |last_index| {
        calls2.lock().unwrap().push(last_index);
        match last_index {
            1 => Some(item(2, "第二章", "第二章正文")),
            2 => Some(item(3, "第三章", "第三章正文")),
            _ => None,
        }
    });
    mgr.speak_queue(
        vec![item(1, "第一章", "第一章正文")],
        SpeakOptions::default(),
        Some(cb),
    )
    .unwrap();

    assert!(
        wait_until(Duration::from_secs(4), || mgr.status().state == TtsState::Idle),
        "自动续章播完后应回到 Idle"
    );
    assert_eq!(
        mock.completed(),
        vec!["第一章正文", "第二章正文", "第三章正文"]
    );
    assert_eq!(*calls.lock().unwrap(), vec![1, 2, 3]);
}

#[test]
fn auto_next_appended_chapters_are_visible_in_status_total() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(50)));
    let mgr = manager_with(&mock);
    let cb: AutoNextCallback = Arc::new(|last| {
        if last == 1 {
            Some(item(2, "第二章", "第二章正文"))
        } else {
            None
        }
    });
    mgr.speak_queue(
        vec![item(1, "第一章", "第一章正文")],
        SpeakOptions::default(),
        Some(cb),
    )
    .unwrap();

    // 第一章读完后、第二章开始朗读时，total 应变为 2 且 index 为 1。
    assert!(
        wait_until(Duration::from_secs(2), || mock.spoken().len() == 2),
        "应自动开始第二章"
    );
    let st = mgr.status();
    assert_eq!(st.state, TtsState::Speaking);
    assert_eq!(st.chapter_index, Some(2));
    assert_eq!(st.chapter_title.as_deref(), Some("第二章"));
    assert_eq!(st.index, 1);
    assert_eq!(st.total, 2);
    assert!(wait_until(Duration::from_secs(3), || {
        mgr.status().state == TtsState::Idle
    }));
}

#[test]
fn auto_next_disabled_ignores_callback() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(15)));
    let mgr = manager_with(&mock);
    mgr.set_auto_next(false);
    assert!(!mgr.auto_next_enabled());
    let called = Arc::new(AtomicBool::new(false));
    let called2 = called.clone();
    let cb: AutoNextCallback = Arc::new(move |_| {
        called2.store(true, Ordering::SeqCst);
        Some(item(2, "第二章", "不该出现"))
    });
    mgr.speak_queue(
        vec![item(1, "第一章", "第一章正文")],
        SpeakOptions::default(),
        Some(cb),
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        mgr.status().state == TtsState::Idle
    }));
    assert!(!called.load(Ordering::SeqCst));
    assert_eq!(mock.completed(), vec!["第一章正文"]);
    assert_eq!(mgr.status().total, 0);
}

#[test]
fn stop_cancels_queue_and_prevents_auto_next() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(200)));
    let mgr = manager_with(&mock);
    let called = Arc::new(AtomicBool::new(false));
    let called2 = called.clone();
    let cb: AutoNextCallback = Arc::new(move |_| {
        called2.store(true, Ordering::SeqCst);
        Some(item(3, "第三章", "不该被读"))
    });
    mgr.speak_queue(
        vec![item(1, "第一章", "第一章正文"), item(2, "第二章", "第二章正文")],
        SpeakOptions::default(),
        Some(cb),
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));

    mgr.stop().unwrap();
    let st = mgr.status();
    assert_eq!(st.state, TtsState::Idle);
    assert_eq!(st.total, 0);
    assert_eq!(st.chapter_index, None);

    assert!(wait_until(Duration::from_secs(1), || !mock.is_speaking()));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(mock.completed(), Vec::<String>::new(), "被打断的条目不算读完");
    assert_eq!(mock.spoken(), vec!["第一章正文"], "停止后不应再开始新条目");
    assert!(!called.load(Ordering::SeqCst), "停止后不应自动续章");
    assert_eq!(mock.stop_count(), 1);
    assert_eq!(mgr.status().state, TtsState::Idle);
}

#[test]
fn stop_during_auto_next_fetch_does_not_continue() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(10)));
    let mgr = manager_with(&mock);
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let cb: AutoNextCallback = Arc::new(move |_| {
        let _ = entered_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
        // 回调返回晚了：此时 stop 已发生，管理器必须丢弃这一章。
        Some(item(2, "第二章", "第二章正文"))
    });
    mgr.speak_queue(
        vec![item(1, "第一章", "第一章正文")],
        SpeakOptions::default(),
        Some(cb),
    )
    .unwrap();
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("应进入自动续章回调");
    mgr.stop().unwrap();
    assert_eq!(mgr.status().state, TtsState::Idle);

    release_tx.send(()).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(mock.spoken(), vec!["第一章正文"]);
    assert_eq!(mock.completed(), vec!["第一章正文"]);
    assert_eq!(mgr.status().state, TtsState::Idle);
    assert_eq!(mgr.status().total, 0);
}

#[test]
fn pause_and_resume_state_machine() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(80)));
    let mgr = manager_with(&mock);
    mgr.speak_queue(
        vec![item(1, "第一章", "暂停测试正文")],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.is_speaking()));

    mgr.pause().unwrap();
    assert_eq!(mgr.status().state, TtsState::Paused);
    assert_eq!(mock.pause_count(), 1);
    assert!(mock.is_paused());

    // 暂停时长超过原定 80ms，仍不应读完。
    std::thread::sleep(Duration::from_millis(140));
    assert_eq!(mgr.status().state, TtsState::Paused);
    assert_eq!(mock.completed(), Vec::<String>::new());
    // 重复 pause 不应重复下发
    mgr.pause().unwrap();
    assert_eq!(mock.pause_count(), 1);

    mgr.resume().unwrap();
    assert_eq!(mgr.status().state, TtsState::Speaking);
    assert_eq!(mock.resume_count(), 1);
    assert!(wait_until(Duration::from_secs(3), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(mock.completed(), vec!["暂停测试正文"]);

    // 空闲/说话中的无效切换都是空操作
    mgr.resume().unwrap();
    assert_eq!(mock.resume_count(), 1);
    mgr.pause().unwrap();
    assert_eq!(mgr.status().state, TtsState::Idle);
    assert_eq!(mock.pause_count(), 1);
}

#[test]
fn pause_while_fetching_next_chapter_delays_next_item() {
    // 第一章播完、自动续章回调取下一章期间暂停：回调返回后第二章必须等 resume 才开始。
    let mock = Arc::new(MockBackend::new(Duration::from_millis(20)));
    let mgr = manager_with(&mock);
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let cb: AutoNextCallback = Arc::new(move |last| {
        if last == 1 {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            Some(item(2, "第二章", "第二章正文"))
        } else {
            None
        }
    });
    mgr.speak_queue(
        vec![item(1, "第一章", "第一章正文")],
        SpeakOptions::default(),
        Some(cb),
    )
    .unwrap();
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("第一章读完后应进入续章回调");
    assert_eq!(mock.completed(), vec!["第一章正文"]);

    mgr.pause().unwrap();
    assert_eq!(mgr.status().state, TtsState::Paused);
    release_tx.send(()).unwrap();

    // 回调已返回第二章，但暂停中不能开始朗读。
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(mock.spoken(), vec!["第一章正文"]);
    assert_eq!(mgr.status().state, TtsState::Paused);
    assert_eq!(mgr.status().total, 2);
    assert_eq!(mgr.status().chapter_index, Some(2));

    mgr.resume().unwrap();
    assert!(wait_until(Duration::from_secs(3), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(mock.spoken(), vec!["第一章正文", "第二章正文"]);
    assert_eq!(mock.completed(), vec!["第一章正文", "第二章正文"]);
}

#[test]
fn skip_next_interrupts_current_and_moves_on() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(80)));
    let mgr = manager_with(&mock);
    mgr.speak_queue(
        vec![
            item(1, "第一章", "一正文"),
            item(2, "第二章", "二正文"),
            item(3, "第三章", "三正文"),
        ],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));

    mgr.skip_next().unwrap();
    assert!(wait_until(Duration::from_secs(4), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(mock.spoken(), vec!["一正文", "二正文", "三正文"]);
    assert_eq!(mock.completed(), vec!["二正文", "三正文"]);

    // 空闲时 skip 为空操作
    mgr.skip_next().unwrap();
    assert_eq!(mgr.status().state, TtsState::Idle);
}

#[test]
fn skip_next_while_paused_resumes_with_next_item() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(60)));
    let mgr = manager_with(&mock);
    mgr.speak_queue(
        vec![item(1, "第一章", "一正文"), item(2, "第二章", "二正文")],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));
    mgr.pause().unwrap();
    assert_eq!(mgr.status().state, TtsState::Paused);
    mgr.skip_next().unwrap();
    assert!(wait_until(Duration::from_secs(3), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(mock.completed(), vec!["二正文"]);
}

#[test]
fn new_queue_replaces_current_one() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(150)));
    let mgr = manager_with(&mock);
    mgr.speak_queue(
        vec![item(1, "旧", "旧正文")],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));

    mgr.speak_queue(
        vec![item(2, "新", "新正文")],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert_eq!(mgr.status().chapter_index, Some(2));
    assert_eq!(mgr.status().total, 1);
    assert!(wait_until(Duration::from_secs(3), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(mock.completed(), vec!["新正文"]);
    assert_eq!(mock.spoken(), vec!["旧正文", "新正文"]);
}

#[test]
fn stop_then_play_new_queue_works() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(80)));
    let mgr = manager_with(&mock);
    mgr.speak_queue(
        vec![item(1, "旧", "旧正文")],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));
    mgr.stop().unwrap();
    assert!(wait_until(Duration::from_secs(1), || !mock.is_speaking()));

    mgr.speak_queue(
        vec![item(2, "新一", "新一正文"), item(3, "新二", "新二正文")],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(3), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(mock.completed(), vec!["新一正文", "新二正文"]);
    // 旧条目在 stop 后不应复活
    assert_eq!(mock.spoken(), vec!["旧正文", "新一正文", "新二正文"]);
}

#[test]
fn set_rate_override_and_clear_and_voice_options_forwarded() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(5)));
    let mgr = manager_with(&mock);
    mgr.set_rate(260.0);
    assert_eq!(mgr.rate_override(), Some(260.0));

    let opts = SpeakOptions {
        voice: Some("mock-zh".to_string()),
        rate: 120.0,
        volume: Some(0.4),
    };
    mgr.speak_queue(vec![item(1, "t", "正文")], opts, None)
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        mgr.status().state == TtsState::Idle
    }));

    mgr.clear_rate();
    assert_eq!(mgr.rate_override(), None);
    let opts2 = SpeakOptions {
        voice: Some("   ".to_string()),
        rate: 150.0,
        volume: None,
    };
    mgr.speak_queue(vec![item(2, "t", "正文2")], opts2, None)
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        mgr.status().state == TtsState::Idle
    }));

    let got = mock.received_options();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].rate, 260.0, "set_rate 覆盖 opts.rate");
    assert_eq!(got[0].voice.as_deref(), Some("mock-zh"));
    assert_eq!(got[0].volume, Some(0.4));
    assert_eq!(got[1].rate, 150.0, "clear_rate 后使用 opts.rate");
    assert_eq!(got[1].voice, None, "空白音色规范化为 None");
    assert_eq!(got[1].volume, None);
}

#[test]
fn clone_shares_state_and_controls() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(120)));
    let mgr = manager_with(&mock);
    let handle = mgr.clone();
    handle
        .speak_queue(
            vec![item(1, "第一章", "正文")],
            SpeakOptions::default(),
            None,
        )
        .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));
    assert_eq!(mgr.status().state, TtsState::Speaking);
    assert_eq!(handle.status().state, TtsState::Speaking);

    mgr.stop().unwrap();
    assert_eq!(handle.status().state, TtsState::Idle);
    assert!(wait_until(Duration::from_secs(1), || !mock.is_speaking()));
}

#[test]
fn set_backend_switches_to_mock_and_lists_voices() {
    let mgr = TtsManager::new();
    mgr.set_backend(BackendPref::Mock).unwrap();
    assert_eq!(mgr.backend_name(), "mock");
    assert_eq!(mgr.backend_pref(), BackendPref::Mock);
    assert!(mgr.is_available());
    let voices = mgr.voices().unwrap();
    assert_eq!(voices.len(), 2);
    assert!(voices.iter().all(|v| !v.id.is_empty() && !v.lang.is_empty()));

    mgr.set_backend_str("mock").unwrap();
    assert_eq!(mgr.backend_pref(), BackendPref::Mock);
    assert!(mgr.set_backend_str("不存在的后端").is_err());
    // 解析失败不应影响现有后端
    assert_eq!(mgr.backend_name(), "mock");
}

#[test]
fn set_backend_unavailable_keeps_previous_backend() {
    if cfg!(target_os = "windows") {
        return; // Windows 上 SAPI 可能真实可用
    }
    let mock = Arc::new(MockBackend::instant());
    let mgr = manager_with(&mock);
    let err = mgr.set_backend(BackendPref::Sapi).unwrap_err();
    assert!(err.is_unavailable());
    assert_eq!(mgr.backend_name(), "mock");
}

#[test]
fn unavailable_backend_reports_error_on_play() {
    let mgr = TtsManager::with_backend(Arc::new(UnavailableBackend::new("测试：无后端")));
    assert!(!mgr.is_available());
    assert_eq!(mgr.backend_name(), "unavailable");
    let err = mgr
        .speak_queue(
            vec![item(1, "第一章", "正文")],
            SpeakOptions::default(),
            None,
        )
        .unwrap_err();
    assert!(err.is_unavailable());
    assert_eq!(mgr.status().state, TtsState::Idle);
    assert!(mgr.voices().is_err());
    // 空队列不触发后端，仍可安全调用
    mgr.speak_queue(vec![], SpeakOptions::default(), None).unwrap();
    assert_eq!(mgr.status().state, TtsState::Idle);
}

#[test]
fn status_json_matches_api_contract() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(80)));
    let mgr = manager_with(&mock);
    mgr.set_current_book(Some("book-9".into()));
    mgr.speak_queue(
        vec![item(7, "第七章", "正文内容")],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(1), || mock.spoken().len() == 1));

    let value = serde_json::to_value(mgr.status()).unwrap();
    assert_eq!(value["state"], "speaking");
    assert_eq!(value["book_id"], "book-9");
    assert_eq!(value["chapter_index"], 7);
    assert_eq!(value["chapter_title"], "第七章");
    assert_eq!(value["index"], 0);
    assert_eq!(value["total"], 1);
    assert_eq!(value["text_snippet"], "正文内容");
    assert!(value["started_at"].is_i64());

    mgr.stop().unwrap();
    let idle = serde_json::to_value(mgr.status()).unwrap();
    assert_eq!(idle["state"], "idle");
    assert_eq!(idle["index"], 0);
    assert_eq!(idle["total"], 0);
    assert!(idle.get("chapter_index").is_none());
    assert!(idle.get("started_at").is_none());
}

#[test]
fn status_index_advances_through_queue() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(60)));
    let mgr = manager_with(&mock);
    mgr.speak_queue(
        vec![
            item(10, "十", "十正文"),
            item(11, "十一", "十一正文"),
            item(12, "十二", "十二正文"),
        ],
        SpeakOptions::default(),
        None,
    )
    .unwrap();
    let seen = Arc::new(Mutex::new(Vec::<(usize, i64, usize)>::new()));
    let seen2 = seen.clone();
    let mgr2 = mgr.clone();
    let sampler = std::thread::spawn(move || {
        for _ in 0..50 {
            let st = mgr2.status();
            if st.state != TtsState::Idle {
                if let Some(ch) = st.chapter_index {
                    let mut guard = seen2.lock().unwrap();
                    if guard.last().map(|x| x.1) != Some(ch) {
                        guard.push((st.index, ch, st.total));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    });
    assert!(wait_until(Duration::from_secs(4), || {
        mgr.status().state == TtsState::Idle
    }));
    sampler.join().unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen.contains(&(0, 10, 3)), "应看到第一条：{seen:?}");
    assert!(seen.contains(&(1, 11, 3)), "应看到第二条：{seen:?}");
    assert!(seen.contains(&(2, 12, 3)), "应看到第三条：{seen:?}");
}

#[test]
fn auto_next_callback_index_sequence_under_multiple_chapters() {
    let mock = Arc::new(MockBackend::new(Duration::from_millis(5)));
    let mgr = manager_with(&mock);
    let count = Arc::new(AtomicUsize::new(0));
    let count2 = count.clone();
    let cb: AutoNextCallback = Arc::new(move |last| {
        let n = count2.fetch_add(1, Ordering::SeqCst);
        if n < 3 {
            Some(item(last + 1, &format!("第{}章", last + 1), "正文"))
        } else {
            None
        }
    });
    mgr.speak_queue(
        vec![item(6, "第六章", "正文")],
        SpeakOptions::default(),
        Some(cb),
    )
    .unwrap();
    assert!(wait_until(Duration::from_secs(3), || {
        mgr.status().state == TtsState::Idle
    }));
    assert_eq!(mock.spoken().len(), 4);
    assert_eq!(count.load(Ordering::SeqCst), 4);
}
