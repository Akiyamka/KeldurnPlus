//! The two independent login-prelude observations required before the single quest hello.

#[derive(Clone, Default)]
pub(super) struct HelloReadiness {
    tutorial: bool,
    account_data: bool,
    taken: bool,
}

impl HelloReadiness {
    pub(super) fn tutorial_observed(&mut self) {
        self.tutorial = true;
    }

    pub(super) fn account_data_observed(&mut self) {
        self.account_data = true;
    }

    pub(super) fn take_hello(&mut self) -> bool {
        if !self.tutorial || !self.account_data || self.taken {
            return false;
        }
        self.taken = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::HelloReadiness;

    #[test]
    fn both_signal_orders_wait_for_the_other_signal_and_queue_only_once() {
        for signals in [
            [
                HelloReadiness::tutorial_observed,
                HelloReadiness::account_data_observed,
            ],
            [
                HelloReadiness::account_data_observed,
                HelloReadiness::tutorial_observed,
            ],
        ] {
            let mut ready = HelloReadiness::default();
            assert!(!ready.take_hello());
            signals[0](&mut ready);
            assert!(!ready.take_hello());
            signals[0](&mut ready);
            assert!(!ready.take_hello());
            signals[1](&mut ready);
            assert!(ready.take_hello());
            for signal in signals {
                signal(&mut ready);
                assert!(!ready.take_hello());
            }
        }
    }

    #[test]
    fn a_fresh_session_discards_both_observations_and_the_sent_marker() {
        let mut ready = HelloReadiness::default();
        ready.tutorial_observed();
        ready.account_data_observed();
        assert!(ready.take_hello());
        ready = HelloReadiness::default();
        ready.tutorial_observed();
        assert!(!ready.take_hello());
        ready.account_data_observed();
        assert!(ready.take_hello());
    }
}
