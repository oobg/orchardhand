//! One run of the owner's shortcut. Only a fresh start gets a session, and only
//! the next turn can start work. Keep its answers out of the single-request history.

use super::*;

const IDLE: Duration = Duration::from_secs(120);

pub(super) struct Session {
    id: String,
    key: String,
    takes: u64,
    link: u64,
    until: Instant,
    next: u64,
    /// The shortcut is still waiting for the HTTP response.
    hearing: bool,
    /// At most one job or preset, even if the shortcut has already heard "started".
    pending: Option<u64>,
    last: Option<Reply>,
    /// The request, including any verbatim value, until the owner hears its result here.
    awaiting: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    Start {},
    Ask {
        session: String,
        turn: u64,
        text: String,
    },
    End {
        session: String,
    },
}

#[derive(Serialize)]
struct ResponseBody {
    #[serde(flatten)]
    reply: Reply,
    active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<String>,
}

impl ResponseBody {
    fn new(reply: Reply, active: bool) -> Self {
        Self {
            reply,
            active,
            session: None,
        }
    }

    fn closed() -> Self {
        Self::new(
            Reply {
                state: Went::Failed,
                say: "Voice session closed. Start the shortcut again.".into(),
            },
            false,
        )
    }
}

impl Board {
    fn session_for(&mut self, id: &str) -> Option<&mut Session> {
        self.session.as_mut().filter(|s| state::same(&s.id, id))
    }

    pub(super) fn awaits_in_session(&self, name: &str) -> bool {
        self.session.as_ref().and_then(|s| s.awaiting.as_deref()) == Some(name)
    }

    pub(super) fn deadline(&self, job: &Job) -> Instant {
        self.session
            .as_ref()
            .filter(|s| s.pending == Some(job.id))
            .map_or(job.until, |s| job.until.min(s.until))
    }

    pub(super) fn finish_round(&mut self, id: u64, reply: &Reply) -> bool {
        let Some(session) = self.session.as_mut().filter(|s| s.pending == Some(id)) else {
            return false;
        };
        session.pending = None;
        session.last = Some(reply.clone());
        true
    }
}

impl Voice {
    pub(super) fn end_session(&self, board: &mut Board) {
        let Some(id) = board.session.take().and_then(|s| s.pending) else {
            return;
        };
        // Dropping the sender wakes the waiting shortcut. No result from this
        // session should reach "repeat", a later shortcut or a second agent.
        board.jobs.retain(|job| job.id != id);
        if let Some(running) = board.running.as_ref().filter(|r| r.id == id) {
            running.cancel.cancel();
        }
        self.note_waiting(board);
    }

    fn session_owner(&self, key: &str) -> Option<(u64, u64)> {
        let state = self.store.read().ok()?;
        if self.stop.is_cancelled()
            || state.is_taken()
            || !state.is_protected(shortcut::APP)
            || self.key().as_deref() != Some(key)
        {
            return None;
        }
        Some((state.takes(), self.feed.link_generation()?))
    }

    pub(super) fn check_session(&self, board: &mut Board) {
        let Some(session) = &board.session else {
            return;
        };
        if Instant::now() >= session.until
            || self.session_owner(&session.key) != Some((session.takes, session.link))
        {
            self.end_session(board);
            return;
        }
        if let Some(job) = board
            .jobs
            .iter()
            .find(|job| Some(job.id) == session.pending)
        {
            let chosen = allowed(&self.store);
            if chosen.is_empty()
                || job
                    .by
                    .as_ref()
                    .is_some_and(|by| !chosen.contains(&by.connection))
            {
                self.end_session(board);
            }
        }
    }

    fn start_session(&self, key: &str) -> ResponseBody {
        let mut board = self.board();
        self.tidy(&mut board);
        let Some((takes, link)) = self.session_owner(key) else {
            return ResponseBody::closed();
        };
        if board.session.is_some() {
            return ResponseBody::new(
                Reply {
                    state: Went::Failed,
                    say: "Another voice session is open. End it first.".into(),
                },
                false,
            );
        }
        let id = state::secret();
        board.session = Some(Session {
            id: id.clone(),
            key: key.to_owned(),
            takes,
            link,
            until: Instant::now() + IDLE,
            next: 1,
            hearing: false,
            pending: None,
            last: None,
            awaiting: None,
        });
        ResponseBody {
            reply: Reply {
                state: Went::Told,
                say: "Ready. Say stop to take control.".into(),
            },
            active: true,
            session: Some(id),
        }
    }

    fn end_from_phone(&self, id: &str) -> ResponseBody {
        let mut board = self.board();
        self.tidy(&mut board);
        if board.session_for(id).is_none() {
            return ResponseBody::closed();
        }
        self.end_session(&mut board);
        ResponseBody::new(
            Reply {
                state: Went::Told,
                say: "Voice session ended.".into(),
            },
            false,
        )
    }

    async fn round(&self, id: &str, turn: u64, text: &str, key: &str, waits: bool) -> ResponseBody {
        let text = text.trim();
        let language = language(text);
        let mut logs = None;
        let result = self.begin_round(
            id,
            turn,
            Heard {
                text,
                name: &plain(text),
                language,
                key,
            },
            &mut logs,
        );
        if let Some(result) = logs {
            self.log(result);
        }
        let begun = match result {
            Err(response) => return response,
            Ok(None) => return ResponseBody::new(self.stop_all(language).await, false),
            Ok(Some(begun)) => begun,
        };
        // A cancelled HTTP request must not leave work waiting for another agent.
        let mut waiting = Waiting {
            voice: self,
            id,
            armed: true,
        };
        let longest = if waits {
            self.times.answer
        } else {
            Duration::ZERO
        };
        let _ = timeout(longest, begun.came).await;
        let mut board = self.board();
        self.tidy(&mut board);
        waiting.armed = false;
        let Some(session) = board.session_for(id) else {
            return ResponseBody::closed();
        };
        session.hearing = false;
        let reply = match &session.last {
            Some(reply) => {
                session.awaiting = None;
                reply.clone()
            }
            None => pending(language),
        };
        ResponseBody::new(reply, true)
    }

    /// Admit a turn and put its work on the board under the same lock.
    /// None means the owner asked to take control.
    fn begin_round(
        &self,
        id: &str,
        turn: u64,
        heard: Heard<'_>,
        logs: &mut Option<&'static str>,
    ) -> std::result::Result<Option<Begun>, ResponseBody> {
        // Like a single request, taking control needs only the current voice key.
        // stop_all also ends any session and cancels its outstanding work.
        let command = always(heard.text);
        if command == Some(Always::Stop) {
            return if self.key().as_deref() == Some(heard.key) {
                Ok(None)
            } else {
                Err(ResponseBody::closed())
            };
        }
        let mut board = self.board();
        self.tidy(&mut board);
        let Some(session) = board.session_for(id).filter(|s| s.key == heard.key) else {
            return Err(ResponseBody::closed());
        };
        let language = heard.language;
        let tell = |reply| Err(ResponseBody::new(reply, true));
        if turn != session.next {
            return tell(Reply {
                state: Went::Failed,
                say: "That turn is out of order. Nothing was repeated.".into(),
            });
        }
        // A correction withdraws the request. Never infer a replacement from a fragment.
        if correction(heard.text) {
            self.end_session(&mut board);
            let say = match language {
                Language::English => "Session ended. Check what happened before asking again.",
                Language::Korean => "대화를 끝냈어요. 어디까지 했는지 확인한 뒤 다시 부탁하세요.",
            };
            return Err(ResponseBody::new(
                Reply {
                    state: Went::Unclear,
                    say: say.into(),
                },
                false,
            ));
        }
        session.next += 1;
        if session.hearing {
            return tell(pending(language));
        }
        if heard.name.is_empty() {
            return tell(Said::Nothing.reply(language));
        }
        if heard.text.chars().count() > LONGEST {
            return tell(Said::TooLong.reply(language));
        }
        session.until = Instant::now() + IDLE;
        if session.pending.is_some() {
            self.note_waiting(&board);
            return tell(pending(language));
        }
        if session.awaiting.take().is_some()
            && command.is_none()
            && let Some(last) = &session.last
        {
            // The next dictation may be a retry of the work that just finished.
            return tell(words::before(last.clone(), language));
        }
        if let Some(command) = command {
            let fallback = if command == Always::Repeat {
                Said::NoLast
            } else {
                Said::Idle
            };
            return tell(
                session
                    .last
                    .clone()
                    .unwrap_or_else(|| fallback.reply(language)),
            );
        }
        let takes = session.takes;
        let result = self.decide(&mut board, heard, logs, Some(takes));
        let session = board.session_for(id).expect("still under the board lock");
        let begun = match result {
            Ok(begun) => begun,
            Err(refusal) => {
                let reply = match refusal {
                    Refused::Said(said) => said.reply(language),
                    Refused::Elsewhere => return tell(Said::Elsewhere.reply(language)),
                    Refused::Before(reply) => reply,
                };
                session.last = Some(reply.clone());
                return tell(reply);
            }
        };
        session.pending = Some(begun.id);
        session.awaiting = Some(begun.request.clone());
        session.hearing = true;
        session.last = None;
        self.note_waiting(&board);
        Ok(Some(begun))
    }
}

/// Reserved whole words, including a correction at the end of the final dictation.
fn correction(text: &str) -> bool {
    let text: String = text.nfkc().flat_map(char::to_lowercase).collect();
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| matches!(word, "correction" | "정정" | "정정할게" | "아니" | "아니야"))
}

fn pending(language: Language) -> Reply {
    Reply {
        state: Went::Started,
        say: match language {
            Language::English => "Still waiting. Say status or stop.",
            Language::Korean => "아직 기다리고 있어요. 상태를 묻거나 멈추라고 말하세요.",
        }
        .into(),
    }
}

struct Waiting<'a> {
    voice: &'a Voice,
    id: &'a str,
    armed: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut board = self.voice.board();
            if board.session_for(self.id).is_some() {
                self.voice.end_session(&mut board);
            }
        }
    }
}

pub(super) async fn respond(
    State(voice): State<Voice>,
    extract::Path(key): extract::Path<String>,
    Extension(claim): Extension<Claim>,
    body: Body,
) -> Response {
    let request = match receive::<Request>(&voice, &key, &claim, body).await {
        Ok(request) => request,
        Err((status, reply)) => {
            return (status, Json(ResponseBody::new(reply, false))).into_response();
        }
    };
    let key = state::hash(&key);
    let response = match request {
        Request::Start {} => voice.start_session(&key),
        Request::End { session } => voice.end_from_phone(&session),
        Request::Ask {
            session,
            turn,
            text,
        } => {
            let place = voice.hearing.try_acquire();
            voice
                .round(&session, turn, &text, &key, place.is_ok())
                .await
        }
    };
    Json(response).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::state::{Rights, temporary};
    use tokio::time::advance;

    fn setup() -> (Voice, String, String) {
        let store = temporary();
        let now = store.now();
        let (agent, _) = store
            .update(|s| {
                s.protected.insert(shortcut::APP.into());
                s.connect(now, "Test".into(), "test".into(), Rights::ALL, "r".into())
            })
            .unwrap();
        choose(&store, &agent).unwrap();
        let key = state::hash(&turn_on(&store).unwrap());
        let stop = CancellationToken::new();
        let feed = Feed::new(store.dir(), stop.clone());
        (Voice::new(store, None, feed, stop), key, agent)
    }

    #[tokio::test(start_paused = true)]
    async fn status_and_repeat_need_no_plan_and_stop_does_not_wait_for_the_answer() {
        let (voice, key, agent) = setup();
        let id = voice.start_session(&key).session.unwrap();
        let mut asking = std::pin::pin!(voice.round(&id, 1, "water", &key, true));
        assert!(futures_util::poll!(&mut asking).is_pending());
        let (job, ..) = voice.next(&agent).unwrap().unwrap();
        let now = Instant::now();
        for (turn, text) in [(2, "status"), (3, "repeat")] {
            assert_eq!(
                voice.round(&id, turn, text, &key, true).await.reply.state,
                Went::Started
            );
        }
        assert_eq!(Instant::now(), now);
        assert_eq!(voice.board().count, 1);
        let stop = voice.round(&id, 4, "stop", &key, true).await;
        assert_eq!(stop.reply.state, Went::Stopped);
        assert!(stop.reply.say.contains("last action may not have stopped"));
        assert!(stop.reply.say.ends_with("at the computer to go on."));
        assert!(!asking.await.active);
        assert!(voice.answer(&agent, job, "late").is_err());
        assert_eq!(voice.board().count, 1);

        handover::give(&voice.store).unwrap();
        let fresh = voice.start_session(&key).session.unwrap();
        let stop = voice.round(&fresh, 1, "멈춰", &key, true).await;
        assert!(!stop.active);
        assert!(
            stop.reply
                .say
                .contains("마지막 동작은 아직 안 멈췄을 수 있어요")
        );
        assert!(stop.reply.say.ends_with("실행해 주세요."));
    }

    #[tokio::test(start_paused = true)]
    async fn the_owner_can_stop_after_two_minutes_or_on_another_turn() {
        for (text, expired, turn, words) in [
            ("stop", true, 1, "at the computer to go on."),
            ("멈춰", true, 1, "실행해 주세요."),
            ("stop", false, 3, "at the computer to go on."),
        ] {
            let (voice, key, _) = setup();
            let id = voice.start_session(&key).session.unwrap();
            if expired {
                advance(IDLE).await;
                assert!(!voice.round(&id, turn, "status", &key, true).await.active);
                assert!(voice.board().session.is_none());
            }
            let wrong = voice.round(&id, turn, text, "another key", true).await;
            assert_eq!(wrong.reply.state, Went::Failed);
            assert!(!voice.store.read().unwrap().is_taken());
            let stop = voice.round(&id, turn, text, &key, true).await;
            assert_eq!(stop.reply.state, Went::Stopped);
            assert!(stop.reply.say.ends_with(words));
            assert!(!stop.active);
            assert!(voice.board().session.is_none());
            assert!(voice.store.read().unwrap().is_taken());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_new_turns_move_the_two_minute_deadline() {
        let (voice, key, agent) = setup();
        let id = voice.start_session(&key).session.unwrap();
        let almost = IDLE - Duration::from_millis(1);
        advance(almost).await;
        assert!(voice.round(&id, 1, "water", &key, false).await.active);
        advance(almost).await;
        // A retry with different text is still the same turn.
        let again = voice.round(&id, 1, "feed", &key, false).await;
        assert_eq!(again.reply.state, Went::Failed);
        assert_eq!(voice.board().jobs.len(), 1);
        advance(Duration::from_millis(1)).await;
        assert_eq!(voice.next(&agent), Ok(None));
        assert!(!voice.round(&id, 2, "feed", &key, false).await.active);
        assert!(voice.board().session.is_none());

        let id = voice.start_session(&key).session.unwrap();
        voice.round(&id, 1, "water", &key, false).await;
        let (job, ..) = voice.next(&agent).unwrap().unwrap();
        advance(IDLE).await;
        assert!(voice.answer(&agent, job, "late").is_err());
        assert!(!voice.round(&id, 2, "status", &key, false).await.active);
        assert!(voice.board().last.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn losing_the_shortcut_while_it_waits_retires_its_turn() {
        let (voice, key, agent) = setup();
        let id = voice.start_session(&key).session.unwrap();
        {
            let mut asking = std::pin::pin!(voice.round(&id, 1, "water", &key, true));
            assert!(futures_util::poll!(&mut asking).is_pending());
            assert_eq!(voice.board().jobs.len(), 1);
        }
        assert_eq!(voice.next(&agent), Ok(None));
        assert!(!voice.round(&id, 2, "water", &key, false).await.active);
    }
}
