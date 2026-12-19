use std::rc::Rc;

use gpui::{App, Entity, IntoElement, RenderOnce, Styled as _, Window, px};
use i18n::t;
use ui::{Button, Field, Form, Input, Modal};

type Action = Rc<dyn Fn(&(), &mut Window, &mut App)>;

/// Modal dialog asking the user to type a verification code (such as an Apple two-factor code).
#[derive(IntoElement)]
pub(crate) struct ChallengePrompt {
    detail: String,
    input: Entity<Input>,
    submit: Option<Action>,
    cancel: Option<Action>,
}

impl ChallengePrompt {
    pub(crate) fn new(detail: String, input: Entity<Input>) -> Self {
        Self {
            detail,
            input,
            submit: None,
            cancel: None,
        }
    }

    pub(crate) fn on_submit(
        mut self,
        handler: impl Fn(&(), &mut Window, &mut App) + 'static,
    ) -> Self {
        self.submit = Some(Rc::new(handler));
        self
    }

    pub(crate) fn on_cancel(
        mut self,
        handler: impl Fn(&(), &mut Window, &mut App) + 'static,
    ) -> Self {
        self.cancel = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ChallengePrompt {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            detail,
            input,
            submit,
            cancel,
        } = self;
        let dismissed = cancel.clone();
        let (submitted, escaped) = (submit.clone(), cancel.clone());

        Modal::new("challenge-prompt", t!("login-challenge-title"))
            .w(px(420.))
            .close_button()
            .detail(detail)
            .child(
                Form::new("challenge-form")
                    .field(Field::new(&input, cx).label(t!("login-challenge-hint")))
                    .on_submit(move |_, window, cx| {
                        if let Some(submit) = &submitted {
                            submit(&(), window, cx);
                        }
                    })
                    .on_dismiss(move |_, window, cx| {
                        if let Some(cancel) = &escaped {
                            cancel(&(), window, cx);
                        }
                    }),
            )
            .action(
                Button::new("cancel-challenge")
                    .ghost()
                    .label(t!("common-cancel"))
                    .on_click(move |_, window, cx| {
                        if let Some(cancel) = &cancel {
                            cancel(&(), window, cx);
                        }
                    }),
            )
            .action(
                Button::new("submit-challenge")
                    .primary()
                    .label(t!("login-challenge-submit"))
                    .on_click(move |_, window, cx| {
                        if let Some(submit) = &submit {
                            submit(&(), window, cx);
                        }
                    }),
            )
            .on_dismiss(move |_, window, cx| {
                if let Some(dismissed) = &dismissed {
                    dismissed(&(), window, cx);
                }
            })
    }
}
