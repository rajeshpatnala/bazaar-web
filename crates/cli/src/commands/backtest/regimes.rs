//! The partial run's regime source (F9E slice 15b0b): the scanner's formula for every bar.
//! The market regime is `classify` over the market index bars closed on or before the bar's day,
//! the stock regime over the symbol's own bars up to and including the bar, both with the
//! `[regime]` params and `Extras::default()`, as `scanner/src/runner.rs`. No bar after the day.

use bazaar_backtest::engine::RegimeProvider;
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::Candle;
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::Instrument;
use bazaar_regime::{ClassifyError, Extras, RegimeParams, RegimeState, Series, classify};
use bazaar_strategies::{PortfolioView, StrategyContext};
use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;
use thiserror::Error;

use crate::backtest::trade_date;

/// Why the regimes of a symbol's bars could not be built.
#[derive(Debug, Error)]
pub enum RegimesError {
    /// The market index has no bar on a day the symbol has one: its regime that day is unknown.
    #[error("the market index has no bar for {0}")]
    NoIndexBar(NaiveDate),
    /// `classify` refused a prefix (bad params or a broken series).
    #[error("{0}")]
    Classify(#[from] ClassifyError),
}

/// The (market, stock) regime of every bar of one symbol, worked out once up front.
#[derive(Debug)]
pub struct CliRegimes(Vec<(DateTime<Tz>, RegimeState, RegimeState)>);

impl CliRegimes {
    /// The regimes of each of `stock`'s bars; `index` is the market index's daily bars in date
    /// order. Too few bars give `classify`'s own warm-up state, as the scanner.
    /// Cost: `classify` reruns on each growing prefix of both series, O(n^2) per symbol (CR-349-1);
    /// fine for the short ranges run today, slow for multi-year runs until a one-pass series.
    ///
    /// # Errors
    /// `NoIndexBar` when the index has no bar on a day of `stock`; `Classify` as `classify`.
    pub fn new(p: &RegimeParams, index: &[Candle], stock: &[Candle]) -> Result<Self, RegimesError> {
        let mut out = Vec::with_capacity(stock.len());
        for (i, bar) in stock.iter().enumerate() {
            let day = trade_date(bar);
            // Index bars closed on or before `day`; the last must be that day's own.
            let n = index.partition_point(|c| trade_date(c) <= day);
            let closed = index.get(..n).unwrap_or_default();
            if closed.last().map(trade_date) != Some(day) {
                return Err(RegimesError::NoIndexBar(day));
            }
            let own = stock.get(..=i).unwrap_or_default();
            out.push((
                bar.close_time(),
                classify(closed, p, Series::Market, Extras::default())?,
                classify(own, p, Series::Stock, Extras::default())?,
            ));
        }
        Ok(Self(out))
    }
}

impl RegimeProvider for CliRegimes {
    /// The regimes of the view's last bar; `None` for a view over other bars than those given
    /// to [`CliRegimes::new`] (never the case in the run, which passes the same bars).
    fn context<'a>(
        &'a self,
        view: &DataView<'_>,
        instrument: &'a Instrument,
        portfolio: &'a PortfolioView,
        calendar: &'a MarketCalendar,
    ) -> Option<StrategyContext<'a>> {
        let (at, market, stock) = self.0.get(view.len().checked_sub(1)?)?;
        (view.last()?.close_time() == *at).then_some(StrategyContext {
            instrument,
            market_regime: market,
            stock_regime: stock,
            portfolio,
            calendar,
        })
    }
}
