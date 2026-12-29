//! Hybrid synchronization on a fake phone with a reconciled event stream.
//! Paused time makes a missed cache hit cost exactly 150 ms.
use super::*;

async fn daemon() -> (Shared, Control, Read) {
    let (phone, control, how) = monitored_phone(false).await;
    let control = control.synchronizing(&how.reader, || Some(vec![BANK.into()]));
    (phone, control, how)
}

#[tokio::test(start_paused = true)]
async fn switcher_cards_veto_even_a_changed_root_or_a_truncated_list() {
    for late_card in [false, true] {
        let (phone, control, how) = daemon().await;
        control.read_tree(how.clone()).await.unwrap().told.set();
        {
            let mut p = at(&phone);
            p.heard.as_ref().unwrap().log.changed(false);
            let tree = tree_of(&mut p);
            tree.app_name = Some(" ".into());
            if late_card {
                tree.elements.resize(3001, RawElement::default());
            }
            tree.elements.last_mut().unwrap().traits = Some(1 << 62);
        }
        let result = control.read_tree(how).await;
        assert!(matches!(result, Err(Unread::Refused(Reason::AppSwitcher))));
        let reads = at(&phone).tree_requests;
        {
            let mut p = at(&phone);
            let tree = tree_of(&mut p);
            tree.has_gaps = true;
            tree.elements.last_mut().unwrap().traits = None;
        }
        assert!(matches!(
            control.read_tree(Read::default()).await,
            Err(Unread::Refused(Reason::AppSwitcher))
        ));
        assert_eq!(at(&phone).tree_requests, reads);
    }
}

#[tokio::test(start_paused = true)]
async fn screen_find_and_wait_share_one_scan_and_keep_distinct_deliveries() {
    let (phone, control, how) = daemon().await;
    let screen = control.read_tree(how.clone()).await.unwrap();
    let began = Instant::now();
    let (found, waited, shown) = tokio::join!(
        control.inspect_tree(how.clone()),
        control.inspect_tree(how.clone()),
        control.read_tree(how.clone()),
    );
    for result in [found, waited, shown] {
        let tree = result.unwrap();
        assert_eq!(tree.captured_at, screen.captured_at);
        assert_eq!(tree.screen.orientation, screen.screen.orientation);
        assert_eq!(tree.front, screen.front);
        assert_ne!(tree.screen_id, screen.screen_id);
    }
    assert!(began.elapsed() < Duration::from_millis(1));
    assert_eq!(at(&phone).questions, 0);
    assert_eq!(at(&phone).tree_requests, 1);
    assert!(at(&phone).pictured.is_empty());

    // A fresh PNG does not displace a still-valid AX map.
    assert_eq!(control.capture().await.unwrap().png, PNG);
    control.inspect_tree(how.clone()).await.unwrap();
    assert_eq!(at(&phone).tree_requests, 1);
    assert_eq!(at(&phone).pictured.len(), 1);

    // An identifier request still needs fresh, complete data.
    control
        .read_tree(Read {
            quick: false,
            ..how
        })
        .await
        .unwrap();
    assert!(at(&phone).tree_requests > 1);
}

#[tokio::test(start_paused = true)]
async fn a_layout_change_preserves_the_foreground_checks_of_each_kind_of_read() {
    let (phone, control, how) = daemon().await;
    control.read_tree(how.clone()).await.unwrap().told.set();

    // As on main, an ordinary quick screen can trust the same reconciled
    // foreground and AX root through a layout-only change.
    at(&phone).heard.as_ref().unwrap().log.changed(false);
    let began = Instant::now();
    control.read_tree(how.clone()).await.unwrap().told.set();
    assert_eq!(began.elapsed(), Duration::from_millis(150));
    assert_eq!(at(&phone).tree_requests, 2);
    assert_eq!(at(&phone).questions, 0);

    // A partial delivery used to go through read_tree with is_part set.
    // Sharing its cache key must not waive the closing process list on a miss.
    at(&phone).heard.as_ref().unwrap().log.changed(false);
    let began = Instant::now();
    let inspected = control.inspect_tree(how.clone()).await.unwrap();
    assert_eq!(began.elapsed(), Duration::from_millis(1150));
    assert_eq!(at(&phone).tree_requests, 3);
    assert_eq!(at(&phone).questions, 1);

    let began = Instant::now();
    for tree in [
        control.inspect_tree(how.clone()).await.unwrap(),
        control.read_tree(how).await.unwrap(),
    ] {
        assert_eq!(tree.captured_at, inspected.captured_at);
    }
    assert!(began.elapsed() < Duration::from_millis(1));
    assert_eq!(at(&phone).tree_requests, 3);
    assert_eq!(at(&phone).questions, 1);
}

#[tokio::test(start_paused = true)]
async fn a_fresh_inspection_honors_the_same_direct_veto_as_a_partial_read() {
    for inspect in [false, true] {
        let (phone, control, mut how) = daemon().await;
        control.read_tree(how.clone()).await.unwrap().told.set();
        {
            let mut p = at(&phone);
            p.heard.as_ref().unwrap().log.changed(false);
            // Only the independent process list knows about the switch.
            p.lags = Some((
                Front::App(BANK.into()),
                Instant::now() + Duration::from_secs(300),
            ));
            tree_of(&mut p).elements[0].name = Some("Private balance".into());
        }
        let result = if inspect {
            control.inspect_tree(how).await
        } else {
            how.is_part = true;
            control.read_tree(how).await
        };
        assert!(
            matches!(result, Err(Unread::Refused(Reason::KeptOut(Front::App(id)))) if id == BANK)
        );
        assert_eq!(at(&phone).questions, 1);
        assert_eq!(at(&phone).tree_requests, 2);
        sleep(Duration::from_secs(245)).await;
        assert_eq!(at(&phone).tree_requests, 2);
        assert_eq!(at(&phone).captures, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_switch_and_an_idle_correction_each_refresh_once_without_a_picture() {
    let (phone, control, how) = daemon().await;
    control.read_tree(how.clone()).await.unwrap();
    sleep(Duration::from_secs(45)).await;
    assert_eq!(at(&phone).tree_requests, 1);
    switch_to(&phone, Front::App(WEB.into()));
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    tree_of(&mut at(&phone)).elements[0].name = Some("After switch".into());
    sleep(Duration::from_secs(2)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    let tree = control.read_tree(how.clone()).await.unwrap();
    assert_eq!(tree.front, Some(Front::App(WEB.into())));
    assert_eq!(tree.elements[0].name.as_deref(), Some("After switch"));
    assert_eq!(at(&phone).tree_requests, 2);
    tree_of(&mut at(&phone)).elements[0].name = Some("Quiet change".into());
    // Repeated cache hits cannot indefinitely postpone correction.
    for _ in 0..3 {
        sleep(Duration::from_secs(39)).await;
        control.inspect_tree(how.clone()).await.unwrap();
        assert_eq!(at(&phone).tree_requests, 2);
    }
    sleep(Duration::from_secs(4)).await;
    let tree = control.read_tree(how).await.unwrap();
    assert_eq!(tree.elements[0].name.as_deref(), Some("Quiet change"));
    assert_eq!(at(&phone).tree_requests, 3);
    assert!(at(&phone).pictured.is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_input_burst_supersedes_the_previous_deadline_and_refreshes_only_after_lift() {
    let (phone, control, how) = daemon().await;
    let mut batch = steps(vec![point(); 8]);
    batch.show = false;
    batch.keep_out = how.keep_out.clone();
    at(&phone).front_delay = Duration::from_millis(20);
    control.read_tree(how.clone()).await.unwrap();
    // The idle deadline falls between taps.
    sleep(Duration::from_millis(119_800)).await;
    let before = at(&phone).pictured.len();
    let report = control.batch(batch).await;
    assert_eq!(report.stopped, None);
    assert_eq!(taps(&phone), 8);
    assert_eq!(at(&phone).tree_requests, 1);
    assert_eq!(at(&phone).pictured.len(), before);
    sleep(Duration::from_secs(3)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    control.read_tree(how).await.unwrap();
    assert_eq!(at(&phone).tree_requests, 2);
    assert_eq!(at(&phone).pictured.len(), before);
}

#[tokio::test(start_paused = true)]
async fn a_lock_or_protected_transition_cancels_a_running_scan_and_blocks_idle_reads() {
    for front in [Front::Locked, Front::App(BANK.to_uppercase())] {
        let (phone, control, how) = daemon().await;
        control.read_tree(how.clone()).await.unwrap();
        at(&phone).read_delay = Duration::from_secs(10);
        sleep(Duration::from_secs(121)).await;
        assert_eq!(at(&phone).tree_requests, 2);
        switch_to(&phone, front);
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        sleep(Duration::from_secs(245)).await;
        assert_eq!(at(&phone).trees_read, 1);
        assert_eq!(at(&phone).tree_requests, 2);
        assert!(at(&phone).pictured.is_empty());
        assert!(control.read_tree(how).await.is_err());
        assert_eq!(at(&phone).tree_requests, 2);
    }
}

#[tokio::test(start_paused = true)]
async fn refreshed_maps_are_not_proof_of_delivery_and_revocation_stops_future_scans() {
    let (phone, control, mut how) = daemon().await;
    let enabled = Arc::new(AtomicBool::new(true));
    let allow = enabled.clone();
    how.reader = "client".into();
    let control = control.synchronizing(&how.reader, move || {
        allow.load(Ordering::Acquire).then(|| vec![BANK.into()])
    });
    control.read_tree(how.clone()).await.unwrap().told.set();
    sleep(Duration::from_secs(121)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    let report = control.tap_read(TapRead { how, ..reading() }, first).await;
    assert_eq!(report.outcome, Outcome::Sent);
    let scans = at(&phone).tree_requests;
    assert!(scans > 2);
    enabled.store(false, Ordering::Release);
    sleep(Duration::from_secs(245)).await;
    assert_eq!(at(&phone).tree_requests, scans);
}

#[tokio::test(start_paused = true)]
async fn typing_keeps_the_lock_veto_but_never_runs_the_due_idle_scan() {
    let (phone, control, how) = daemon().await;
    at(&phone).front_delay = Duration::from_millis(10);
    control.read_tree(how).await.unwrap();
    sleep(Duration::from_secs(118)).await;
    let (typing, _) =
        tokio::time::timeout(Duration::from_secs(10), typing_on(&phone, control.clone()))
            .await
            .unwrap();
    let scans = at(&phone).tree_requests;
    sleep(Duration::from_secs(2)).await;
    assert!(!typing.is_finished());
    assert_eq!(at(&phone).tree_requests, scans);
    assert!(at(&phone).pictured.is_empty());
    let presses = key_downs(&phone).len();
    switch_to(&phone, Front::Locked);
    let report = typing.await.unwrap();
    assert_eq!(report.outcome, Outcome::Unknown);
    assert!(key_downs(&phone).len() <= presses + 1);
    assert_eq!(at(&phone).tree_requests, scans);
}

#[tokio::test(start_paused = true)]
async fn a_cached_query_and_a_fresh_capture_preempt_an_idle_scan() {
    let (phone, control, how) = daemon().await;
    control.read_tree(how.clone()).await.unwrap();
    at(&phone).read_delay = Duration::from_secs(3);
    sleep(Duration::from_secs(121)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    assert_eq!(at(&phone).trees_read, 1);
    let began = Instant::now();
    at(&phone).before_picture = Some(|p| assert_eq!(p.trees_read, 1));
    let (tree, shot) = tokio::join!(biased;
        control.read_tree(how),
        control.capture(),
    );
    assert!(tree.unwrap().complete);
    assert_eq!(shot.unwrap().png, PNG);
    let p = at(&phone);
    assert_eq!(p.tree_requests, 2);
    assert_eq!(p.trees_read, 1);
    assert_eq!(p.pictured.len(), 1);
    assert!(began.elapsed() < Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn taking_control_interrupts_an_idle_scan_and_forgets_its_subscription() {
    let (phone, control, how) = daemon().await;
    control.read_tree(how).await.unwrap();
    at(&phone).read_delay = Duration::from_secs(15);
    sleep(Duration::from_secs(121)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    let before = Instant::now();
    let rest = control.hand_over("taken_over").await;
    assert!(rest.at_rest && rest.lifted);
    assert!(before.elapsed() < Duration::from_secs(1));
    control.hand_back();
    sleep(Duration::from_secs(245)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    assert_eq!(at(&phone).trees_read, 1);
}

#[tokio::test(start_paused = true)]
async fn an_explicit_read_after_lift_consumes_the_one_pending_refresh() {
    let (phone, control, how) = daemon().await;
    let tap = TapRead {
        how: how.clone(),
        ..reading()
    };
    let report = control.tap_read(tap, first).await;
    assert_eq!(report.outcome, Outcome::Sent);
    control.read_tree(how).await.unwrap();
    let scans = at(&phone).tree_requests;
    sleep(Duration::from_secs(4)).await;
    assert_eq!(at(&phone).tree_requests, scans);
    assert!(at(&phone).pictured.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_missed_switch_cannot_relabel_a_protected_ax_root() {
    for automatic in [false, true] {
        let (phone, control, how) = daemon().await;
        control.read_tree(how.clone()).await.unwrap();
        {
            // The listener and the direct process list both still say Notes.
            let mut p = at(&phone);
            let tree = tree_of(&mut p);
            tree.app_name = Some("Bank".into());
            tree.elements[0].name = Some("Private balance".into());
            if !automatic {
                p.heard.as_ref().unwrap().log.changed(false);
            }
        }
        if automatic {
            sleep(Duration::from_secs(122)).await;
            assert_eq!(at(&phone).trees_read, 2);
        }
        // Neither a retry nor a partial delivery may adopt the conflicting
        // name as the new baseline.
        assert!(matches!(
            control.inspect_tree(how.clone()).await,
            Err(Unread::Refused(Reason::ScreenMoved))
        ));
        assert!(matches!(
            control.read_tree(how.clone()).await,
            Err(Unread::Refused(Reason::ScreenMoved))
        ));
        tree_of(&mut at(&phone)).app_name = Some("메모".into());
        tree_of(&mut at(&phone)).elements[0].name = Some("Public".into());
        let restored = control.read_tree(how).await.unwrap();
        assert_eq!(restored.elements[0].name.as_deref(), Some("Public"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_switch_waits_for_the_process_list_after_the_motion_has_settled() {
    // Drive notifications by hand so regular heartbeats cannot accidentally
    // end the 1.5 s moving interval.
    let phone = watched();
    {
        let mut p = at(&phone);
        p.stream = None;
        p.front_delay = Duration::from_millis(20);
        p.read_delay = Duration::from_millis(150);
        let heard = Publisher::default();
        tell(&heard, p.front.clone());
        heard.log.reconciled();
        p.heard = Some(heard);
    }
    let how = Read {
        quick: true,
        ..keep_out(BANK)
    };
    let control = Control::start(
        Fake(phone.clone()),
        Limits {
            unseen: Duration::from_secs(300),
            ..Limits::default()
        },
    )
    .synchronizing(&how.reader, || Some(vec![BANK.into()]));
    control.read_tree(how.clone()).await.unwrap();
    let switched = switch_to(&phone, Front::App(WEB.into()));
    {
        let p = at(&phone);
        p.heard.as_ref().unwrap().send_modify(|h| {
            h.as_mut().unwrap().moving_since = Some(switched);
        });
    }
    // The real monitor settles at 1.5 s and only asks for the list at 2 s.
    sleep(Duration::from_millis(1500)).await;
    switch_to(&phone, Front::App(WEB.into()));
    sleep(Duration::from_millis(550)).await;
    assert_eq!(at(&phone).tree_requests, 1);
    {
        let mut p = at(&phone);
        p.heard.as_ref().unwrap().log.reconciled();
        tree_of(&mut p).app_name = Some("Browser".into());
        tree_of(&mut p).elements[0].name = Some("Updated".into());
    }
    // The first heartbeat after the independent list announces readiness.
    sleep(Duration::from_millis(250)).await;
    switch_to(&phone, Front::App(WEB.into()));
    sleep(Duration::from_secs(3)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    let tree = control.inspect_tree(how.clone()).await.unwrap();
    assert_eq!(tree.elements[0].name.as_deref(), Some("Updated"));
    assert_eq!(at(&phone).tree_requests, 2);
    // The new root established by this refresh also guards the next scan.
    tree_of(&mut at(&phone)).app_name = Some("Bank".into());
    sleep(Duration::from_secs(122)).await;
    assert!(control.inspect_tree(how).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_slow_idle_scan_cannot_delay_the_first_contact_of_eight_taps() {
    let (phone, control, how) = daemon().await;
    let mut batch = steps(vec![point(); 8]);
    batch.keep_out = how.keep_out.clone();
    batch.show = false;
    at(&phone).front_delay = Duration::from_millis(20);
    control.read_tree(how).await.unwrap();
    at(&phone).read_delay = Duration::from_secs(10);
    sleep(Duration::from_secs(121)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    assert_eq!(at(&phone).trees_read, 1);
    at(&phone).read_delay = Duration::from_millis(150);
    let began = Instant::now();
    let report = control.batch(batch).await;
    assert_eq!(report.stopped, None);
    assert_eq!(taps(&phone), 8);
    let first = at(&phone).times[0] - began;
    println!("First of eight contacts during a ten-second idle read: {first:?}");
    assert!(
        first < Duration::from_millis(500),
        "first contact after {first:?}"
    );
    assert_eq!(at(&phone).trees_read, 1);
    assert_eq!(at(&phone).tree_requests, 2);
    sleep(Duration::from_secs(11)).await;
    assert_eq!(at(&phone).trees_read, 2);
    assert_eq!(at(&phone).tree_requests, 3);
}

#[tokio::test(start_paused = true)]
async fn without_a_monitor_a_refused_capture_cannot_authorize_a_point() {
    let phone = phone();
    let control = start(&phone).synchronizing("cli", || Some(vec![BANK.into()]));
    assert_eq!(control.front().await.unwrap(), Front::App(APP.into()));
    at(&phone).before_picture = Some(|p| p.front = Front::App(BANK.into()));
    let withheld = control.capture().await.unwrap();
    assert_eq!(control.front().await.unwrap(), Front::App(BANK.into()));
    at(&phone).front = Front::App(APP.into());
    at(&phone).readable = false;
    let report = control
        .tap(Tap {
            seen: Some(withheld.id),
            ..middle()
        })
        .await;
    assert_eq!(report.outcome, Outcome::NotSent);
    sleep(Duration::from_secs(245)).await;
    assert_eq!(at(&phone).captures, 1);
    assert!(at(&phone).events.is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_first_scan_also_rejects_a_known_protected_ax_name() {
    let phone = phone();
    {
        let mut p = at(&phone);
        p.apps = vec![App {
            name: "Bank".into(),
            bundle_id: BANK.to_uppercase(),
            version: None,
        }];
        tree_of(&mut p).app_name = Some("Bank".into());
    }
    let control = start(&phone).synchronizing("cli", || Some(vec![BANK.into()]));
    control.apps().await.unwrap();
    let how = Read {
        quick: true,
        reader: "cli".into(),
        ..keep_out(BANK)
    };
    assert!(matches!(
        control.read_tree(how).await,
        Err(Unread::Refused(Reason::ScreenMoved))
    ));
    assert_eq!(at(&phone).trees_read, 1);
}

#[tokio::test(start_paused = true)]
async fn a_stale_monitor_cannot_overrule_a_direct_veto_during_idle_correction() {
    let phone = watched();
    at(&phone).stream = None;
    at(&phone).read_delay = Duration::from_millis(150);
    telling_as(&phone, Front::App(APP.into()));
    at(&phone).heard.as_ref().unwrap().log.reconciled();
    let control = start(&phone).synchronizing("cli", || Some(vec![BANK.into()]));
    let how = Read {
        quick: true,
        reader: "cli".into(),
        ..keep_out(BANK)
    };
    control.read_tree(how.clone()).await.unwrap().told.set();
    // Even the AX label is unchanged. Only the independent list can veto this.
    at(&phone).front = Front::App(BANK.into());
    tree_of(&mut at(&phone)).elements[0].name = Some("Private balance".into());
    sleep(Duration::from_secs(122)).await;
    assert_eq!(at(&phone).trees_read, 2);
    let questions = at(&phone).questions;
    // Same-app heartbeats and layout changes must not rearm the 240 s scan.
    at(&phone).heard.as_ref().unwrap().log.changed(false);
    sleep(Duration::from_secs(123)).await;
    assert_eq!(at(&phone).tree_requests, 2);
    assert_eq!(at(&phone).questions, questions);
    assert_eq!(at(&phone).captures, 0);
    assert!(control.inspect_tree(how).await.is_err());
    assert_eq!(at(&phone).tree_requests, 2);
}

#[tokio::test(start_paused = true)]
async fn only_a_new_foreground_restarts_automatic_reads_after_a_direct_veto() {
    for veto in [Front::App(BANK.into()), Front::Locked] {
        let (phone, control, how) = daemon().await;
        control.read_tree(how.clone()).await.unwrap().told.set();
        at(&phone).lags = Some((veto, Instant::now() + Duration::from_secs(300)));
        sleep(Duration::from_secs(122)).await;
        assert_eq!(at(&phone).tree_requests, 2);
        assert_eq!(at(&phone).questions, 1);

        // Movement in the stale app is not evidence of another foreground.
        at(&phone).heard.as_ref().unwrap().send_modify(|h| {
            h.as_mut().unwrap().moving_since = Some(Instant::now());
        });
        sleep(Duration::from_secs(2)).await;
        // An unconfirmed switch that falls back to the same stale app
        // cannot restart the timer either.
        switch_to(&phone, Front::App(WEB.into()));
        sleep(Duration::from_secs(2)).await;
        switch_to(&phone, Front::App(APP.into()));
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        sleep(Duration::from_secs(245)).await;
        assert_eq!(at(&phone).tree_requests, 2);
        assert_eq!(at(&phone).questions, 1);
        assert_eq!(at(&phone).captures, 0);

        at(&phone).lags = None;
        switch_to(&phone, Front::App(WEB.into()));
        at(&phone).heard.as_ref().unwrap().log.reconciled();
        sleep(Duration::from_secs(3)).await;
        assert_eq!(at(&phone).tree_requests, 3);
        let tree = control.inspect_tree(how).await.unwrap();
        assert_eq!(tree.front, Some(Front::App(WEB.into())));
        assert_eq!(at(&phone).tree_requests, 3);
    }
}
