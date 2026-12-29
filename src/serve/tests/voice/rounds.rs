//! Through the iPhone-only door, using dictation results and a pretend iPhone.
use super::*;

impl Phone {
    fn rounds(&self, body: Value) -> reqwest::RequestBuilder {
        http()
            .post(format!("{}/{}/rounds", self.address, self.key))
            .json(&body)
    }

    async fn post_round(&self, body: Value) -> Value {
        let response = self.rounds(body).send().await.unwrap();
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn start(&self) -> String {
        let response = self.post_round(json!({"action":"start"})).await;
        assert_eq!(response["active"], true);
        response["session"].as_str().unwrap().to_owned()
    }

    async fn ask(&self, session: &str, turn: u64, text: &str) -> Value {
        self.post_round(json!({"action":"ask", "session":session, "turn":turn, "text":text}))
            .await
    }

    async fn end(&self, session: &str) -> Value {
        self.post_round(json!({"action":"end", "session":session}))
            .await
    }
}

#[tokio::test]
async fn a_running_preset_belongs_to_the_shortcut_that_supplied_the_text() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    save(
        server,
        "note",
        &format!("see --type text --name Nowhere\n{WRITE}"),
    );
    let session = phone.start().await;
    assert_eq!(phone.say("Note 1-2").await.0, "started");
    wait_while!(server.phone.actions().is_empty());
    assert_eq!(phone.say("NO-TE   1-2").await.0, "started");
    let reply = phone.ask(&session, 1, "Note 1-2").await;
    assert_eq!(reply["state"], "failed");
    assert!(reply["say"].as_str().unwrap().contains("other shortcut"));
    assert!(!reply.to_string().contains("1-2"));
    let (state, busy) = phone.say("Note 12").await;
    assert_eq!(state, "failed", "{busy}");
    assert!(busy.contains("still running"), "{busy}");
    let other = phone.ask(&session, 2, "Note 12").await;
    assert_eq!(other["say"], busy);
    assert_eq!(server.phone.actions(), [format!("open {APP}")]);
    voice::turn_off(&server.store).unwrap();
}

#[tokio::test]
async fn the_single_shortcut_checks_the_exact_text_of_a_pending_turn() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    save(
        server,
        "note",
        &format!("see --type text --name Nowhere\n{WRITE}"),
    );
    let session = phone.start().await;
    let first = phone.ask(&session, 1, "Note A_b!").await;
    assert_eq!(first["state"], "started");
    wait_while!(server.phone.actions().is_empty());
    let (_, same) = phone.say("NOTE  A_b!").await;
    assert!(same.contains("other shortcut"), "{same}");
    for different in ["a_b!", "A_b", "A_ b!", "Ab!", "Ａ_b!"] {
        let (state, busy) = phone.say(&format!("Note {different}")).await;
        assert_eq!(state, "failed", "{busy}");
        assert!(busy.contains("still running"), "{busy}");
    }
    assert_eq!(server.phone.actions(), [format!("open {APP}")]);
    phone.end(&session).await;
}

#[tokio::test]
async fn only_an_explicit_start_accepts_turns_and_each_runs_once() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(server, "lamp", PRESET);
    save(server, "send", &format!("{PRESET} --ask"));
    let wrong = Phone {
        address: phone.address.clone(),
        key: server.shortcut(),
    };
    assert_eq!(
        wrong
            .rounds(json!({"action":"start"}))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let bad = phone.rounds(json!({"action":"start","text":"lamp"}));
    assert_eq!(bad.send().await.unwrap().status(), 400);
    assert_eq!(phone.ask("missing", 1, "lamp").await["active"], false);
    let id = phone.start().await;
    assert_eq!(
        phone.post_round(json!({"action":"start"})).await["active"],
        false
    );
    assert_eq!(phone.ask(&id, 2, "lamp").await["state"], "failed");
    assert_eq!(phone.ask(&id, 1, "send").await["state"], "failed");
    assert!(server.phone.actions().is_empty());
    let (a, b) = tokio::join!(phone.ask(&id, 2, "lamp"), phone.ask(&id, 2, "lamp"));
    let states = [&a["state"], &b["state"]];
    assert!(states.iter().any(|s| **s == "done"));
    assert!(states.iter().any(|s| **s == "failed"));
    let actions = server.phone.actions();
    assert_eq!(actions.len(), 3);
    assert_eq!(phone.ask(&id, 2, "lamp").await["state"], "failed");
    assert_eq!(
        phone.ask(&id, 3, "repeat").await["say"],
        "lamp: all steps were done."
    );
    server
        .store
        .update(|s| s.protected.insert(APP.into()))
        .unwrap();
    assert_eq!(phone.ask(&id, 4, "lamp").await["state"], "failed");
    assert_eq!(server.phone.actions(), actions);
    assert_eq!(phone.end(&id).await["active"], false);
    assert_eq!(phone.ask(&id, 5, "lamp").await["active"], false);
    assert_eq!(phone.say("status").await.0, "told");
}

#[tokio::test]
async fn an_agent_answers_one_turn_at_a_time_and_only_in_that_session() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    let id = phone.start().await;
    assert_eq!(phone.ask(&id, 1, "water").await["state"], "started");
    assert_eq!(phone.ask(&id, 2, "feed").await["state"], "started");
    let first = next(server).await;
    assert_eq!(first["text"], "water");
    assert!(first["note"].as_str().unwrap().contains("no approval"));
    answer(server, &first["request"], "Watered").await;
    assert_eq!(next(server).await["request"], Value::Null);
    let said = phone.ask(&id, 3, "status").await;
    assert_eq!(
        said["say"],
        "Your agent says: Watered. End of your agent's answer."
    );
    phone.ask(&id, 4, "feed").await;
    let second = next(server).await;
    assert_eq!(second["text"], "feed");
    assert_eq!(phone.end(&id).await["active"], false);
    let fresh = phone.start().await;
    assert_ne!(fresh, id);
    assert_eq!(phone.ask(&id, 5, "water").await["active"], false);
    phone.end(&id).await;
    assert_eq!(
        answer(server, &second["request"], "late").await["isError"],
        true
    );
    assert_eq!(
        phone.ask(&fresh, 1, "repeat").await["say"],
        "There is nothing to repeat."
    );
    assert_eq!(next(server).await["request"], Value::Null);
    assert!(phone.say("repeat").await.1.contains("nothing to repeat"));
}

#[tokio::test]
async fn taking_control_or_losing_the_link_ends_the_session_even_after_recovery() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    let _serving = handover::serve(&server.store).unwrap();
    for reason in ["phone", "voice", "link", "agent"] {
        let id = phone.start().await;
        phone.ask(&id, 1, "water").await;
        let job = next(server).await;
        match reason {
            "phone" => {
                let key = server.shortcut();
                assert_eq!(server.take(&key).await.0, 200);
                handover::give(&server.store).unwrap();
            }
            "voice" => {
                let stopped = phone.ask(&id, 2, "멈춰").await;
                assert_eq!(stopped["state"], "stopped");
                assert_eq!(stopped["active"], false);
                assert!(server.store.read().unwrap().is_taken());
                handover::give(&server.store).unwrap();
            }
            "link" => {
                server.feed.link_down(true);
                server.feed.link_down(false);
            }
            _ => {
                let (other, _) = connect(&server.store, Rights::ALL, &server.site.resource());
                voice::choose(&server.store, &other).unwrap();
                server.store.update(|s| s.disconnect(&server.id)).unwrap();
                assert_eq!(server.voice.next(&other), Ok(None));
            }
        }
        assert!(
            server
                .voice
                .answer(&server.id, job["request"].as_u64().unwrap(), "late")
                .is_err()
        );
        assert_eq!(phone.ask(&id, 2, "feed").await["active"], false, "{reason}");
        assert_eq!(server.voice.next(&server.id), Ok(None));
    }
}

#[tokio::test]
async fn ending_on_the_phone_releases_the_waiter_and_discards_the_preset_result() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    save(
        server,
        "slow",
        &format!("see --type text --name Nowhere\n{PRESET}"),
    );
    let id = phone.start().await;
    let ending = async {
        wait_while!(server.phone.actions().is_empty());
        phone.end(&id).await
    };
    let (reply, ended) = tokio::join!(phone.ask(&id, 1, "slow"), ending);
    assert_eq!(ended["active"], false);
    assert_eq!(reply["active"], false);
    wait_while!(server.voice.runs());
    assert_eq!(server.phone.actions(), [format!("open {APP}")]);
    assert!(phone.say("repeat").await.1.contains("nothing to repeat"));
}

#[tokio::test]
async fn a_late_answer_is_heard_once_before_more_work_can_start() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    let id = phone.start().await;
    phone.ask(&id, 1, "water").await;
    let job = next(server).await;
    answer(server, &job["request"], "Watered").await;
    let reply = phone.ask(&id, 2, "water").await;
    assert!(reply["say"].as_str().unwrap().contains("Watered"));
    assert_eq!(next(server).await["request"], Value::Null);
    phone.ask(&id, 3, "water").await;
    assert_eq!(next(server).await["text"], "water");
    let fresh_key = voice::turn_on(&server.store).unwrap();
    let phone = Phone {
        address: phone.address,
        key: fresh_key,
    };
    assert_eq!(phone.ask(&id, 4, "water").await["active"], false);
    assert_eq!(next(server).await["request"], Value::Null);
}

#[tokio::test]
async fn ending_a_session_leaves_a_single_request_alone() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    assert_eq!(phone.say("singles").await.0, "kept");
    let id = phone.start().await;
    phone.ask(&id, 1, "rounds").await;
    phone.end(&id).await;
    let job = next(server).await;
    assert_eq!(job["text"], "singles");
    answer(server, &job["request"], "Done").await;
    assert_eq!(next(server).await["request"], Value::Null);
    assert!(phone.say("repeat").await.1.contains("Done"));
}

#[tokio::test]
async fn two_dictations_get_their_own_spoken_answers_in_sequence() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let id = phone.start().await;
    for (turn, text, reply) in [(1, "water", "Watered"), (2, "feed", "Fed")] {
        let working = async {
            let request = loop {
                let request = next(server).await;
                if !request["request"].is_null() {
                    break request;
                }
                sleep(Duration::from_millis(5)).await;
            };
            assert_eq!(request["text"], text);
            answer(server, &request["request"], reply).await;
        };
        let (spoken, ()) = tokio::join!(phone.ask(&id, turn, text), async {
            timeout(Duration::from_secs(6), working).await.unwrap();
        });
        assert_eq!(spoken["active"], true);
        assert_eq!(spoken["state"], "answered");
        assert_eq!(
            spoken["say"],
            format!("Your agent says: {reply}. End of your agent's answer.")
        );
    }
    assert_eq!(phone.end(&id).await["active"], false);
}

#[tokio::test]
async fn closing_the_waiting_http_connection_drops_the_job() {
    let (both, phone) = heard(|_| {}).await;
    let server = &both.server;
    let id = phone.start().await;
    let asking = phone.rounds(json!({"action":"ask", "session":id, "turn":1, "text":"water"}));
    let task = tokio::spawn(asking.send());
    wait_while!(server.voice.next(&server.id).unwrap().is_none());
    task.abort();
    assert!(task.await.is_err());
    wait_while!(server.voice.next(&server.id).unwrap().is_some());
    assert_eq!(phone.ask(&id, 2, "feed").await["active"], false);
}

#[tokio::test]
async fn a_similar_name_asks_for_clarification_and_a_correction_withdraws_work() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    save(server, "lamp", PRESET);
    let id = phone.start().await;
    let partial =
        phone.rounds(json!({"action":"ask","session":id,"turn":1,"text":"lamp","partial":true}));
    assert_eq!(partial.send().await.unwrap().status(), 400);
    let near = phone.ask(&id, 1, "lamps").await;
    assert_eq!(near["state"], "failed");
    assert!(near["say"].as_str().unwrap().contains("lamp"));
    assert_eq!(next(server).await["request"], Value::Null);
    assert_eq!(phone.ask(&id, 2, "lamp, correction").await["active"], false);
    let id = phone.start().await;
    phone.ask(&id, 1, "water").await;
    let job = next(server).await;
    assert_eq!(phone.ask(&id, 2, "아니, 정정").await["active"], false);
    assert_eq!(
        answer(server, &job["request"], "late").await["isError"],
        true
    );
    assert_eq!(next(server).await["request"], Value::Null);
    assert!(server.phone.actions().is_empty());
}

#[tokio::test]
async fn a_late_single_answer_stays_with_the_single_shortcut() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    assert_eq!(phone.say("water").await.0, "kept");
    let job = next(server).await;
    answer(server, &job["request"], "Single result").await;
    let id = phone.start().await;
    let other = phone.ask(&id, 1, "Water!").await;
    assert!(!other.to_string().contains("Single result"));
    assert_eq!(
        phone.ask(&id, 2, "repeat").await["say"],
        "There is nothing to repeat."
    );
    assert_eq!(next(server).await["request"], Value::Null);
    let (state, say) = phone.say("water").await;
    assert_eq!(state, "answered");
    assert!(say.contains("Single result"));
    assert_eq!(next(server).await["request"], Value::Null);
}

#[tokio::test]
async fn a_late_round_answer_stays_with_its_session() {
    let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
    let server = &both.server;
    let id = phone.start().await;
    phone.ask(&id, 1, "water").await;
    let job = next(server).await;
    answer(server, &job["request"], "Session result").await;
    let (_, say) = phone.say("Water!").await;
    assert!(!say.contains("Session result"));
    assert_eq!(next(server).await["request"], Value::Null);
    assert!(phone.say("repeat").await.1.contains("nothing to repeat"));
    let reply = phone.ask(&id, 2, "water").await;
    assert!(reply["say"].as_str().unwrap().contains("Session result"));
    assert_eq!(next(server).await["request"], Value::Null);
}

#[tokio::test]
async fn the_other_shortcut_cannot_duplicate_pending_work() {
    for single_first in [true, false] {
        let (both, phone) = heard(|voice| voice.times.answer = Duration::ZERO).await;
        let server = &both.server;
        let id = phone.start().await;
        let ask = async |single, turn| {
            if single {
                phone.say("water").await;
            } else {
                phone.ask(&id, turn, "water").await;
            }
        };
        ask(single_first, 1).await;
        ask(!single_first, 1).await;
        let job = next(server).await;
        assert_eq!(job["text"], "water");
        ask(!single_first, 2).await;
        answer(server, &job["request"], "Watered").await;
        assert_eq!(next(server).await["request"], Value::Null);
        if single_first {
            assert_eq!(
                phone.ask(&id, 3, "repeat").await["say"],
                "There is nothing to repeat."
            );
            assert!(phone.say("water").await.1.contains("Watered"));
        } else {
            assert!(phone.say("repeat").await.1.contains("nothing to repeat"));
            let reply = phone.ask(&id, 2, "water").await;
            assert!(reply["say"].as_str().unwrap().contains("Watered"));
        }
    }
}
