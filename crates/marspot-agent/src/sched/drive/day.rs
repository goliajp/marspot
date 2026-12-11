//! The switches the day's two caps leave one pass of the main thread:
//! the planner's (every switch of the fleet in a day) and today's rule's
//! (its resting moves stop once the day holds that many switches).
//!
//! Both count every switch the scheduler chooses (`clock::counts_today`).
//! A scan decides each pane against the count as the scan began, so several panes can be
//! given the day's last slot, and the planner's orders read the same
//! count; whoever carries the scan out draws every switch from this one
//! budget, worked out when the scan is handed over.  A timed order needs
//! a slot of the fleet's cap, a resting move one of each; a move off a
//! refusing account or one running short is made whatever is left, and
//! uses up none.

/// The switches left to one pass under each cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DayLeft {
    pub fleet: usize,
    pub rest: usize,
}

impl DayLeft {
    /// Nothing may be switched: a scan not yet handed over.
    pub const NONE: DayLeft = DayLeft { fleet: 0, rest: 0 };

    /// Under caps `fleet` and `rest` with `counted` switches of the day
    /// made or on their way.
    pub fn at(fleet: usize, rest: usize, counted: usize) -> DayLeft {
        DayLeft { fleet: fleet.saturating_sub(counted), rest: rest.saturating_sub(counted) }
    }

    /// A timed order may be made.
    pub fn order_ok(self) -> bool {
        self.fleet > 0
    }

    /// A resting move may be made.
    pub fn rest_ok(self) -> bool {
        self.fleet > 0 && self.rest > 0
    }

    /// One switch was made.
    pub fn spend(&mut self) {
        self.fleet = self.fleet.saturating_sub(1);
        self.rest = self.rest.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sched_drive_day_one_slot_left_is_one_switch_whichever_takes_it() {
        let mut d = DayLeft::at(16, 8, 7);
        assert_eq!(d, DayLeft { fleet: 9, rest: 1 });
        assert!(d.order_ok() && d.rest_ok());
        d.spend();
        assert!(d.order_ok() && !d.rest_ok(), "a timed switch took today's rule's last slot");
        let mut d = DayLeft::at(8, 8, 7);
        d.spend();
        assert!(!d.order_ok() && !d.rest_ok());
        d.spend();
        assert_eq!(d, DayLeft::NONE, "a forced move past the cap leaves nothing, not less");
        assert_eq!(DayLeft::at(8, 8, 12), DayLeft::NONE);
    }
}
