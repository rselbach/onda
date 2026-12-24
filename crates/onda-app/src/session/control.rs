//! Adapter from the live resource owners to the pure Blood reducer in
//! onda-domain/blood/session.blood. Function arguments contain no handles.
use super::blood;
use super::{Actor, Phase, SessionId, Stage, StartKind, Step, UserMessage};

#[repr(u8)]
#[derive(Clone, Copy)]
pub(super) enum Control {
    Menu = 0,
    Begin = 1,
    End = 2,
    Hotkey = 3,
    Retry = 4,
    Release = 5,
    Abort = 6,
    Escape = 7,
    ToggleUp = 8,
    AutomaticUp = 9,
    Provisional = 10,
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub(super) enum Active {
    Idle = 0,
    Starting = 1,
    Aborting = 2,
    Recording = 3,
    Tail = 4,
    Decoding = 5,
    Cleaning = 6,
    Saving = 7,
    Delivering = 8,
}

impl Actor {
    fn active(&self) -> Active {
        match &self.phase {
            Phase::Idle => Active::Idle,
            Phase::Starting(_) => Active::Starting,
            Phase::Aborting(_) => Active::Aborting,
            Phase::Recording(_) => Active::Recording,
            Phase::Transcribing(session) => match &session.stage {
                Stage::Tail { .. } => Active::Tail,
                Stage::Pipeline { step, .. } => match step {
                    Step::Decoding { .. } => Active::Decoding,
                    Step::Cleaning { .. } => Active::Cleaning,
                    Step::Saving { .. } => Active::Saving,
                    Step::Delivering { .. } => Active::Delivering,
                },
            },
        }
    }

    pub(super) fn accepts(&self, id: SessionId, stage: Active) -> bool {
        self.current_id().is_some_and(|current| {
            blood::onda_completion(self.active() as u8, current.0, id.0, stage as u8)
        })
    }

    pub(super) fn control(&mut self, event: Control) {
        let retrying =
            matches!(&self.phase, Phase::Aborting(start) if start.kind == StartKind::Retry);
        let kind = match event {
            Control::Retry => StartKind::Retry,
            _ => StartKind::Record {
                provisional: matches!(event, Control::Provisional),
            },
        };
        let decision = blood::onda_control(
            self.active() as u8,
            event as u8,
            self.restarting,
            self.model_ready(),
            self.failed_audio.is_some(),
            retrying,
        );
        match decision {
            0 => {}
            1 => self.begin_check(kind),
            2 => self.resume_start(kind),
            3 => {
                let message = if self.declined() {
                    UserMessage::ModelNotDownloaded
                } else {
                    UserMessage::ModelNotReady
                };
                if self.notify(message) {
                    self.setup_guidance();
                }
            }
            4 => {
                self.notify(UserMessage::StillTranscribing);
            }
            5 => self.stop_without_tail(),
            6 => self.stop_with_tail(),
            7 => self.abort_start(),
            8 => self.cancel(),
            _ => tracing::error!(decision, "unknown session decision"),
        }
    }
}
