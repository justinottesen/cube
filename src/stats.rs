//! The figures a session is judged by: rolling averages of five and twelve,
//! the best of each, and the session's mean.
//!
//! An "average of five" is not a mean. The best and the worst of the five
//! are set aside and the other three are averaged, so one lucky or unlucky
//! solve cannot carry it. A DNF counts as the worst; two of them and there
//! is no average. Twelve works the same way, with ten left in the middle.
//!
//! Everything is worked out from times as they are shown, in whole
//! hundredths of a second, so the figures can be checked by hand against the
//! list.

use std::fmt;
use std::time::Duration;

use crate::penalty::Outcome;
use crate::timer::format_time;

const HUNDREDTH: Duration = Duration::from_millis(10);

/// An average over a run of solves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Average {
    /// To the nearest hundredth of a second.
    Time(Duration),
    /// More solves in the run failed than can be set aside.
    Dnf,
}

impl Average {
    pub fn time(self) -> Option<Duration> {
        match self {
            Average::Time(time) => Some(time),
            Average::Dnf => None,
        }
    }
}

impl fmt::Display for Average {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Average::Time(time) => f.pad(&format_time(*time)),
            Average::Dnf => f.pad("DNF"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// For each solve, the average of the five ending with it: `None` for
    /// the first four, which have no five behind them.
    pub ao5: Vec<Option<Average>>,
    /// Likewise for twelve.
    pub ao12: Vec<Option<Average>>,
    /// The best single time, penalties included.
    pub best: Option<Duration>,
    pub best_ao5: Option<Duration>,
    pub best_ao12: Option<Duration>,
    /// The plain mean of every solve that was not a DNF.
    pub mean: Option<Duration>,
    /// How many solves that is.
    pub counted: usize,
}

impl Stats {
    /// From a session's results, oldest first.
    pub fn of(results: &[Outcome]) -> Self {
        // As shown: cut to hundredths. `None` is a DNF.
        let times: Vec<Option<u64>> = results
            .iter()
            .map(|outcome| match outcome {
                Outcome::Time { total, .. } => Some((total.as_millis() / 10) as u64),
                Outcome::Dnf => None,
            })
            .collect();
        let rolling = |size: usize| -> Vec<Option<Average>> {
            (0..times.len()).map(|last| (last + 1 >= size).then(|| average(&times[last + 1 - size..=last]))).collect()
        };
        let best_of = |averages: &[Option<Average>]| averages.iter().flatten().filter_map(|average| average.time()).min();
        let (ao5, ao12) = (rolling(5), rolling(12));
        let finished: Vec<u64> = times.iter().flatten().copied().collect();
        Self {
            best: finished.iter().min().map(|&hundredths| hundredths as u32 * HUNDREDTH),
            best_ao5: best_of(&ao5),
            best_ao12: best_of(&ao12),
            mean: mean(&finished),
            counted: finished.len(),
            ao5,
            ao12,
        }
    }
}

/// The average of a run of solves, in hundredths, with the best and worst
/// twentieth of them (rounded up: one each for five or twelve) set aside.
fn average(run: &[Option<u64>]) -> Average {
    let aside = run.len().div_ceil(20);
    let mut sorted: Vec<u64> = run.iter().map(|time| time.unwrap_or(u64::MAX)).collect();
    sorted.sort_unstable();
    let middle = &sorted[aside..sorted.len() - aside];
    // DNFs sort last. One that is still in the middle cannot be averaged.
    match middle.last() {
        Some(&u64::MAX) | None => Average::Dnf,
        Some(_) => Average::Time(mean(middle).unwrap()),
    }
}

/// The mean of some times in hundredths, to the nearest hundredth, halves up.
fn mean(hundredths: &[u64]) -> Option<Duration> {
    let count = hundredths.len() as u64;
    (count > 0).then(|| ((hundredths.iter().sum::<u64>() * 2 + count) / (count * 2)) as u32 * HUNDREDTH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Results from seconds; a negative number is a DNF.
    fn results(seconds: &[f64]) -> Vec<Outcome> {
        let outcome = |&seconds: &f64| match seconds < 0.0 {
            true => Outcome::Dnf,
            false => Outcome::Time { total: Duration::from_secs_f64(seconds), added: 0 },
        };
        seconds.iter().map(outcome).collect()
    }

    fn shown(averages: &[Option<Average>]) -> Vec<String> {
        averages.iter().map(|average| average.map_or("-".to_owned(), |average| average.to_string())).collect()
    }

    fn secs(seconds: f64) -> Option<Duration> {
        Some(Duration::from_secs_f64(seconds))
    }

    #[test]
    fn an_average_of_five_sets_the_best_and_worst_aside() {
        let stats = Stats::of(&results(&[10.0, 12.0, 11.0, 30.0, 5.0]));
        // 5 and 30 aside; (10 + 12 + 11) / 3.
        assert_eq!(shown(&stats.ao5), ["-", "-", "-", "-", "11.00"]);
        assert_eq!(stats.best_ao5, secs(11.0));
        assert_eq!(stats.best, secs(5.0));
        assert_eq!(stats.mean, secs(13.6));
        assert_eq!(stats.counted, 5);
        assert_eq!(stats.best_ao12, None);
    }

    #[test]
    fn it_rolls_along_with_the_solves() {
        let stats = Stats::of(&results(&[10.0, 12.0, 11.0, 30.0, 5.0, 11.0, 13.0]));
        // [12 11 30 5 11] -> (12 + 11 + 11) / 3;  [11 30 5 11 13] -> (11 + 11 + 13) / 3.
        assert_eq!(shown(&stats.ao5), ["-", "-", "-", "-", "11.00", "11.33", "11.67"]);
        assert_eq!(stats.best_ao5, secs(11.0));
    }

    #[test]
    fn one_dnf_is_the_worst_and_two_spoil_the_average() {
        let stats = Stats::of(&results(&[10.0, -1.0, 11.0, 12.0, 13.0, -1.0, 9.0]));
        // [10 D 11 12 13] -> (11 + 12 + 13) / 3;  [D 11 12 13 D] -> DNF;  [11 12 13 D 9] -> (11 + 12 + 13) / 3.
        assert_eq!(shown(&stats.ao5), ["-", "-", "-", "-", "12.00", "DNF", "12.00"]);
        assert_eq!(stats.best_ao5, secs(12.0));
        // The mean leaves DNFs out, and says how many solves it is of.
        assert_eq!(stats.mean, secs(11.0));
        assert_eq!(stats.counted, 5);
        assert_eq!(stats.best, secs(9.0));
    }

    #[test]
    fn an_average_of_twelve_keeps_the_middle_ten() {
        let mut seconds: Vec<f64> = (1..=12).map(f64::from).collect();
        let stats = Stats::of(&results(&seconds));
        // 1 and 12 aside; the mean of 2..=11.
        assert_eq!(shown(&stats.ao12)[11], "6.50");
        assert_eq!(shown(&stats.ao12)[10], "-");
        assert_eq!(stats.best_ao12, secs(6.5));
        seconds[3] = -1.0;
        assert_eq!(shown(&Stats::of(&results(&seconds)).ao12)[11], "7.30", "the DNF is the one set aside: mean of 2, 3, 5..=12");
        seconds[7] = -1.0;
        assert_eq!(shown(&Stats::of(&results(&seconds)).ao12)[11], "DNF");
        assert_eq!(Stats::of(&results(&seconds)).best_ao12, None);
    }

    #[test]
    fn figures_come_from_the_times_as_shown() {
        // Shown as 10.00, 10.01, 10.01 (cut, not rounded), with 9.99 and 12.00 aside.
        let stats = Stats::of(&results(&[10.009, 10.019, 10.011, 9.999, 12.0]));
        // (10.00 + 10.01 + 10.01) / 3 = 10.0067, to the nearest hundredth.
        assert_eq!(shown(&stats.ao5)[4], "10.01");
        assert_eq!(stats.best, secs(9.99));
        // Halves round up: (10.00 + 10.01) / 2 = 10.005.
        assert_eq!(Stats::of(&results(&[10.0, 10.01])).mean, secs(10.01));
    }

    #[test]
    fn penalties_are_part_of_the_time() {
        let plus_two = Outcome::Time { total: Duration::from_secs(12), added: 2 };
        let stats = Stats::of(&[plus_two, Outcome::Dnf]);
        assert_eq!((stats.best, stats.mean, stats.counted), (secs(12.0), secs(12.0), 1));
    }

    #[test]
    fn an_empty_session_has_no_figures() {
        assert_eq!(Stats::of(&[]), Stats::default());
        let only_dnfs = Stats::of(&results(&[-1.0, -1.0]));
        assert_eq!((only_dnfs.best, only_dnfs.mean, only_dnfs.counted), (None, None, 0));
    }
}
