//! Entry sizing: `risk::size_with_cost` priced by the real cost model.

use bazaar_core::instrument::Instrument;
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use bazaar_risk::sizing::{Sized, SizingError, SizingInput, size_with_cost};
use bazaar_risk::types::{Side, Tri};
use bazaar_strategies::Signal;
use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::state::{ov, snap};
use super::{RunSpec, fill_params};
use crate::fill::{FillParams, slip_amount};
use crate::types::{BacktestError, Leg, LegInstrument, LegSide, Product};

pub(super) fn cash_leg(
    symbol: &str,
    token: u32,
    product: Product,
    side: LegSide,
    qty: Qty,
    price: Price,
    trade_date: NaiveDate,
) -> Leg {
    Leg {
        instrument_token: token,
        symbol: symbol.to_owned(),
        segment: Segment::Equity,
        instrument: LegInstrument::Cash,
        product,
        side,
        qty,
        price,
        trade_date,
    }
}

/// Estimated rupee cost of one round trip at `qty`: the entry leg and the stop-exit leg priced by
/// the real cost model, each plus its slippage estimate, never below the `risk.toml` floor. DP
/// (first delivery sell of the day, `[dp]`) is not in the estimate: a known understatement of about
/// Rs 15 per trade against the risk budget. Shared by sizing and the gate adapter's `CostModel`,
/// so the gate re-sizes with the same numbers the engine used.
pub(crate) fn round_trip_cost(
    spec: &RunSpec<'_>,
    fp: &FillParams<'_>,
    (entry, stop): (Price, Price),
    qty: u32,
    (token, date): (u32, NaiveDate),
) -> Result<Decimal, BacktestError> {
    let symbol = &spec.history.identity().symbol;
    let leg = |side, price| cash_leg(symbol, token, spec.product, side, Qty(qty), price, date);
    let one = |l: &Leg, pct, ticks| -> Result<Decimal, BacktestError> {
        let slip = slip_amount(l.price.value(), pct, ticks, fp.tick, fp.slippage_multiplier)?;
        let charges = spec
            .cost
            .charges_excl_dp(l)?
            .total()
            .ok_or_else(|| ov("charges"))?;
        slip.checked_mul(Decimal::from(qty))
            .and_then(|s| s.checked_add(charges))
            .ok_or_else(|| ov("sizing cost"))
    };
    let buy = one(
        &leg(LegSide::Buy, entry),
        fp.slippage.entry_pct,
        fp.slippage.entry_min_ticks,
    )?;
    let sell = one(
        &leg(LegSide::Sell, stop),
        fp.slippage.stop_pct,
        fp.slippage.stop_min_ticks,
    )?;
    let total = buy.checked_add(sell).ok_or_else(|| ov("sizing cost"))?;
    Ok(total.max(spec.limits.min_charges_slippage_buffer))
}

/// Size a signal with `risk::size_with_cost`, priced by [`round_trip_cost`], with the lot and
/// tick of `inst`, the decision bar's row (`date` is the fill day, for charge rates). Cost-model errors
/// (`NoRateSet`, `Overflow`) propagate; a sizing refusal (budget or cap below one lot) is the
/// inner `Err` with its reason.
pub(super) fn size_entry(
    spec: &RunSpec<'_>,
    inst: &Instrument,
    signal: &Signal,
    equity: Decimal,
    token: u32,
    date: NaiveDate,
) -> Result<Result<Sized, SizingError>, BacktestError> {
    let fp = &fill_params(spec, inst.tick_size);
    let entry = snap(inst.tick_size, signal.entry_high)?;
    let stop = snap(inst.tick_size, signal.stop)?;
    let estimate = |qty: u32| round_trip_cost(spec, fp, (entry, stop), qty, (token, date));
    // Surface a cost-model error once, up front; the closure below then only sees known costs.
    estimate(inst.lot_size)?;
    let cost = |qty: u32| estimate(qty).map_or(Tri::Unknown, Tri::Known);
    let input = SizingInput {
        equity,
        side: Side::Buy,
        entry: entry.value(),
        stop: stop.value(),
        lot_size: inst.lot_size,
        tick_size: inst.tick_size,
        buffer: Tri::Unknown,
        overridden: false,
    };
    Ok(size_with_cost(spec.limits, &input, &cost))
}
