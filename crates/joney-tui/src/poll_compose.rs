//! The poll composer: a question, the answers to it, and how many of them one
//! person may pick.
//!
//! A terminal has one line to type into, so this is a short sequence of steps
//! rather than a form. The status line says which step is up and what enter does
//! next. Nothing goes out until the last enter, and the step before it shows the
//! whole poll back so the last press is a decision.

use joney_protocol::Command;

/// WhatsApp's own limit on how many answers one poll may offer.
pub const MAX_ANSWERS: usize = 12;

/// WhatsApp's own limit on the question, counted in characters rather than
/// bytes.
pub const MAX_QUESTION_CHARS: usize = 255;

/// WhatsApp's own limit on one answer, counted in characters rather than bytes.
pub const MAX_ANSWER_CHARS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Question,
    Answer,
    Count,
    Confirm,
}

#[derive(Debug, Clone)]
pub struct PollCompose {
    pub chat_jid: String,
    pub chat_name: String,
    pub question: String,
    pub answers: Vec<String>,
    pub buffer: String,
    pub step: Step,
    pub max_answers: u32,
    pub client_id: String,
    /// Why the last enter did nothing, when it did: the words were over a limit
    /// WhatsApp sets, and they are still in the line.
    pub note: Option<String>,
}

impl PollCompose {
    pub fn new(chat_jid: String, chat_name: String, client_id: String) -> Self {
        Self {
            chat_jid,
            chat_name,
            question: String::new(),
            answers: Vec::new(),
            buffer: String::new(),
            step: Step::Question,
            max_answers: 1,
            client_id,
            note: None,
        }
    }

    /// What the status line says: which step is up, what has been typed, and
    /// what enter does next.
    pub fn line(&self) -> String {
        let base = match self.step {
            Step::Question => format!(
                "poll to {} · question: {} · enter goes to the answers, esc cancels",
                self.chat_name, self.buffer
            ),
            Step::Answer => format!(
                "poll to {} · answer {}: {} · enter adds it, and an empty line when done ({} so far)",
                self.chat_name,
                self.answers.len() + 1,
                self.buffer,
                self.answers.len()
            ),
            Step::Count => format!(
                "poll to {} · how many may one person pick? 1 or 2, enter keeps {}",
                self.chat_name, self.max_answers
            ),
            Step::Confirm => format!(
                "poll to {} · \"{}\" with {} answers, {} each · enter sends it, esc goes back",
                self.chat_name,
                self.question,
                self.answers.len(),
                if self.max_answers == 1 {
                    "one"
                } else {
                    "up to two"
                }
            ),
        };
        match &self.note {
            Some(note) => format!("{note} \u{b7} {base}"),
            None => base,
        }
    }

    pub fn type_char(&mut self, c: char) {
        self.note = None;
        match self.step {
            // The count is one key, not a line of text. "2" needs two answers to
            // mean anything, so it is ignored on a poll that has only one.
            Step::Count => match c {
                '1' => self.max_answers = 1,
                '2' => {
                    if self.answers.len() >= 2 {
                        self.max_answers = 2;
                    }
                }
                _ => {}
            },
            _ => self.buffer.push(c),
        }
    }

    pub fn backspace(&mut self) {
        self.note = None;
        if self.step != Step::Count {
            self.buffer.pop();
        }
    }

    /// Enter. It answers a command only on the last step; everything before that
    /// only moves the composer on.
    pub fn enter(&mut self) -> Option<Command> {
        match self.step {
            Step::Question => {
                let question = self.buffer.trim().to_string();
                if question.is_empty() {
                    return None;
                }
                // A question longer than WhatsApp takes would be a poll that
                // failed after every answer had been typed, so it stops here
                // with the words still in the line.
                let length = question.chars().count();
                if length > MAX_QUESTION_CHARS {
                    self.note = Some(format!(
                        "that question is {length} characters, and a poll question takes at most {MAX_QUESTION_CHARS}"
                    ));
                    return None;
                }
                self.question = question;
                self.buffer.clear();
                self.step = Step::Answer;
                None
            }
            Step::Answer => {
                let answer = self.buffer.trim().to_string();
                if !answer.is_empty() && answer.chars().count() > MAX_ANSWER_CHARS {
                    self.note = Some(format!(
                        "that answer is {} characters, and an answer takes at most {MAX_ANSWER_CHARS}",
                        answer.chars().count()
                    ));
                    return None;
                }
                if !answer.is_empty() {
                    if self.answers.len() < MAX_ANSWERS {
                        self.answers.push(answer);
                        self.buffer.clear();
                    }
                    return None;
                }
                // An empty line with two answers already in is how the typing
                // ends. One answer is not a poll, so it does not move on.
                if self.answers.len() >= 2 {
                    self.step = Step::Count;
                }
                None
            }
            Step::Count => {
                if self.max_answers > self.answers.len() as u32 {
                    self.max_answers = 1;
                }
                self.step = Step::Confirm;
                None
            }
            Step::Confirm => Some(Command::SendPoll {
                chat_jid: self.chat_jid.clone(),
                question: self.question.clone(),
                options: self.answers.clone(),
                max_answers: self.max_answers,
                client_id: self.client_id.clone(),
            }),
        }
    }

    /// Escape: step back one. It answers whether the whole composer should close,
    /// which is only true from the first step. A question already typed is put
    /// back in the line rather than thrown away.
    pub fn back(&mut self) -> bool {
        match self.step {
            Step::Question => true,
            Step::Answer => {
                self.step = Step::Question;
                self.buffer = self.question.clone();
                false
            }
            Step::Count => {
                self.step = Step::Answer;
                false
            }
            Step::Confirm => {
                self.step = Step::Count;
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn composer() -> PollCompose {
        PollCompose::new(
            String::from("9198@s.whatsapp.net"),
            String::from("Aarav"),
            String::from("local-1"),
        )
    }

    fn type_line(poll: &mut PollCompose, text: &str) {
        for c in text.chars() {
            poll.type_char(c);
        }
    }

    #[test]
    fn a_question_or_answer_over_the_limit_stays_in_the_line_and_says_so() {
        let mut poll = composer();
        type_line(&mut poll, &"q".repeat(MAX_QUESTION_CHARS + 1));
        assert!(poll.enter().is_none(), "a question too long goes nowhere");
        assert_eq!(poll.step, Step::Question, "the question step stays up");
        assert_eq!(
            poll.buffer.chars().count(),
            MAX_QUESTION_CHARS + 1,
            "with the words still in the line"
        );
        assert!(
            poll.line().contains("255"),
            "and the line names the limit: {}",
            poll.line()
        );

        // Exactly the limit is a question.
        let mut poll = composer();
        type_line(&mut poll, &"q".repeat(MAX_QUESTION_CHARS));
        poll.enter();
        assert_eq!(poll.step, Step::Answer, "255 characters is a question");

        // An answer over the limit is not added, and the step stays where it is.
        type_line(&mut poll, &"a".repeat(MAX_ANSWER_CHARS + 1));
        assert!(poll.enter().is_none(), "the step does not move on");
        assert!(
            poll.answers.is_empty(),
            "and the answer was not added to the poll"
        );
        assert_eq!(
            poll.buffer.chars().count(),
            MAX_ANSWER_CHARS + 1,
            "the words stay in the line"
        );
        assert!(
            poll.line().contains("100"),
            "the line names the limit: {}",
            poll.line()
        );
    }

    /// The whole way through the composer: a question, two answers, how many
    /// can be picked, then a send that carries all three. This had no `#[test]`
    /// on it, so it was compiled and never run, and the path a person actually
    /// takes to make a poll was the one path nothing proved.
    #[test]
    fn a_question_and_two_answers_become_a_poll() {
        let mut poll = composer();
        type_line(&mut poll, "where do we eat");
        assert!(poll.enter().is_none(), "the question does not send");
        assert_eq!(poll.step, Step::Answer);
        type_line(&mut poll, "thai");
        poll.enter();
        type_line(&mut poll, "noodles");
        poll.enter();
        poll.enter();
        assert_eq!(poll.step, Step::Count);
        poll.enter();
        assert_eq!(poll.step, Step::Confirm);
        match poll.enter() {
            Some(Command::SendPoll {
                question,
                options,
                max_answers,
                ..
            }) => {
                assert_eq!(question, "where do we eat");
                assert_eq!(options, vec![String::from("thai"), String::from("noodles")]);
                assert_eq!(max_answers, 1);
            }
            _ => panic!("the last enter sends the poll"),
        }
    }

    #[test]
    fn one_answer_is_not_a_poll_and_an_empty_question_goes_nowhere() {
        let mut poll = composer();
        assert!(poll.enter().is_none(), "an empty question does not move on");
        assert_eq!(poll.step, Step::Question, "it stays on the question");
        type_line(&mut poll, "where do we eat");
        poll.enter();
        type_line(&mut poll, "thai");
        poll.enter();
        poll.enter();
        assert_eq!(
            poll.step,
            Step::Answer,
            "one answer cannot become a poll, so the composer stays"
        );
    }

    #[test]
    fn picking_two_needs_two_answers_and_escape_steps_back() {
        let mut poll = composer();
        type_line(&mut poll, "pick two");
        poll.enter();
        type_line(&mut poll, "one");
        poll.enter();
        type_line(&mut poll, "two");
        poll.enter();
        poll.enter();
        assert_eq!(poll.step, Step::Count);
        poll.type_char('2');
        assert_eq!(poll.max_answers, 2, "two answers can both be picked");
        poll.enter();
        assert_eq!(poll.step, Step::Confirm);
        assert!(!poll.back(), "escape on the last step goes back, not out");
        assert_eq!(poll.step, Step::Count);
        assert!(!poll.back());
        assert_eq!(poll.step, Step::Answer);
        assert!(!poll.back());
        assert_eq!(poll.step, Step::Question);
        assert_eq!(
            poll.buffer, "pick two",
            "the question is put back rather than thrown away"
        );
        assert!(poll.back(), "and escape on the question closes the composer");
    }
}
