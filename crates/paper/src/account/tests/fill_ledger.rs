//! The pipeline's ledger port on the paper account (F10 AC-32; review PR 393).

use super::*;
use bazaar_execution::fills::LedgerRefusal as R;
use bazaar_execution::types::Product;

fn line(ref_id: u128, is_buy: bool, qty: u32, epoch: u32) -> FillLine {
    let (symbol, price, product) = ("AAA".into(), d("100"), Product::Cnc);
    FillLine {
        ref_id,
        symbol,
        is_buy,
        qty,
        price,
        product,
        epoch,
    }
}

/// Books `l`, expecting the refusal `r`.
async fn refuses(a: &Acct, l: FillLine, r: R) {
    assert_eq!(a.book(l).await, Err(LedgerFault::Refused(r)));
}

async fn cash(a: &Acct) -> Decimal {
    a.balances().await.unwrap().cash
}

/// RISK-393-5: each booking debits (or credits) the trade at its price and debits the charge
/// the `ChargeSource` gives (2 + 0.5 per unit); a refused sell moves no cash and writes nothing.
#[tokio::test]
async fn fill_ledger_port_debits_trade_and_charge_cash() {
    let (a, repo) = acct_with(Some(d("2")), d("0.5"), "100000");
    let e = open(&a).await;
    a.book(line(3, true, 4, e)).await.unwrap();
    assert_eq!(cash(&a).await, d("99596"), "100000 - 400 - 4");
    a.book(line(3, true, 6, e)).await.unwrap();
    assert_eq!(cash(&a).await, d("98991"), "- 600 - 5");
    assert_eq!(a.booked_qty(3).await, Ok(10));
    let before = repo.lines(0);
    refuses(&a, line(4, false, 11, e), R::NoPosition).await;
    let (mut bbb, mut mis) = (line(4, false, 10, e), line(4, false, 10, e));
    (bbb.symbol, mis.product) = ("BBB".into(), Product::Mis);
    refuses(&a, bbb, R::NoPosition).await;
    refuses(&a, mis, R::NoPosition).await;
    assert_eq!(
        (repo.lines(0), cash(&a).await),
        (before.clone(), d("98991"))
    );
    a.book(line(4, false, 10, e)).await.unwrap();
    assert_eq!(cash(&a).await, d("99984"), "+ 1000 - 7");
    assert_eq!(a.booked_qty(4).await, Ok(10));
    let new = &repo.lines(0)[before.len()..];
    let got: Vec<_> = new.iter().map(|l| (l.kind.as_str(), l.amount)).collect();
    assert_eq!(got, [("charge", d("-7")), ("sell", d("1000"))]);
    assert!(new.iter().all(|l| l.ref_id == Some(4)));
    let f = new[1].fill.clone().unwrap();
    assert_eq!(
        (f.symbol, f.qty, f.product),
        ("AAA".into(), 10, "cnc".into())
    );
}

/// TS-393-1, TS-393-2: each line read back carries the fill's symbol, product, side and amounts;
/// a sell is backed only by the held quantity of its own symbol and product.
#[tokio::test]
async fn fill_ledger_port_books_lines_and_backs_sells_with_the_held_book() {
    let (a, repo) = acct_with(Some(d("2")), d("0.5"), "100000");
    let e = open(&a).await;
    let money = || async { (cash(&a).await, a.balances().await.unwrap().charges_paid) };
    a.book(line(1, true, 10, e)).await.unwrap();
    assert_eq!(money().await, (d("98993"), d("7")), "buy 10: -1000 - 7");
    let sell = |symbol: &str, product| FillLine {
        symbol: symbol.into(),
        product,
        ..line(2, false, 1, e)
    };
    let (lines_before, money_before) = (repo.lines(0), money().await);
    refuses(&a, sell("BBB", Product::Cnc), R::NoPosition).await;
    refuses(&a, sell("AAA", Product::Mis), R::NoPosition).await;
    refuses(&a, line(2, false, 11, e), R::NoPosition).await;
    assert_eq!(
        (repo.lines(0), money().await),
        (lines_before, money_before),
        "a refused sell moves no cash, no charge and writes no line"
    );
    a.book(line(3, true, 1, e)).await.unwrap();
    assert_eq!(money().await, (d("98890.5"), d("9.5")), "buy 1: -100 - 2.5");
    a.book(line(2, false, 11, e)).await.unwrap();
    assert_eq!(money().await, (d("99983"), d("17")), "sell 11: +1100 - 7.5");
    let f = |q| Some(("AAA".to_owned(), q, "cnc".to_owned()));
    let lines = repo.lines(0);
    let got: Vec<_> = lines[1..]
        .iter()
        .map(|l| {
            let fill = l.fill.clone().map(|f| (f.symbol, f.qty, f.product));
            (l.kind.as_str(), l.ref_id, l.amount, fill)
        })
        .collect();
    assert_eq!(
        got,
        [
            ("charge", Some(1), d("-7"), None),
            ("buy", Some(1), d("-1000"), f(10)),
            ("charge", Some(3), d("-2.5"), None),
            ("buy", Some(3), d("-100"), f(1)),
            ("charge", Some(2), d("-7.5"), None),
            ("sell", Some(2), d("1100"), f(11)),
        ]
    );
}

/// RISK-393-1: two sells of the full held quantity race; the held check and the write share
/// the account's lock, so only one books.
#[tokio::test]
async fn fill_ledger_concurrent_sells_never_exceed_held_book() {
    let (a, repo) = acct(Some(d("1")), "100000");
    let e = open(&a).await;
    a.book(line(1, true, 10, e)).await.unwrap();
    let (x, y) = tokio::join!(a.book(line(2, false, 10, e)), a.book(line(3, false, 10, e)));
    let mut got = [x, y];
    got.sort_by_key(Result::is_err);
    assert_eq!(got, [Ok(()), Err(LedgerFault::Refused(R::NoPosition))]);
    let sells = repo.lines(0).iter().filter(|l| l.kind == "sell").count();
    assert_eq!(sells, 1);
    assert_eq!(cash(&a).await, d("99998"), "- 1000 - 1 + 1000 - 1");
}

/// RISK-393-2: a store failure is retryable (`Unavailable`); every rule refusal names the rule.
#[tokio::test]
async fn fill_ledger_refusal_is_distinguished_from_unavailable() {
    let (a, repo) = acct(Some(d("1")), "1000");
    let down = Err(LedgerFault::Unavailable);
    refuses(&a, line(1, true, 1, 1), R::NotOpened).await;
    let e = open(&a).await;
    repo.fail_read.store(true, Ordering::SeqCst);
    assert_eq!(a.booked_qty(1).await, Err(LedgerFault::Unavailable));
    assert_eq!(a.book(line(1, true, 1, e)).await, down);
    repo.fail_read.store(false, Ordering::SeqCst);
    repo.fail_next.store(true, Ordering::SeqCst);
    assert_eq!(a.book(line(1, true, 1, e)).await, down);
    refuses(&a, line(1, true, 10, e), R::InsufficientFunds).await;
    refuses(&a, line(1, false, 1, e), R::NoPosition).await;
    refuses(&a, line(1, true, 0, e), R::InvalidFill).await;
    assert_eq!(repo.lines(0).len(), 1, "only the opening line");
    let (no_rates, _) = acct(None, "1000");
    let e = open(&no_rates).await;
    refuses(&no_rates, line(1, true, 1, e), R::Charges).await;
}

/// RISK-393-10/11, CR-393-6: only faults a retry cannot fix refuse; busy, locked or unknown retry.
#[test]
fn fill_ledger_store_other_fault_is_retried_not_refused() {
    use {LedgerFault::Unavailable as U, RepoError as E};
    let (c, f) = (LedgerFault::Refused(R::Corrupt), |e: E| fault(e.into()));
    assert_eq!([E::Other, E::Conflict, E::Unavailable].map(f), [U; 3]);
    assert_eq!([E::Schema, E::TooLarge, E::Corrupt].map(f), [c; 3]);
}

/// RISK-393-4: a line held across a paper reset is refused and nothing lands in the new session.
#[tokio::test]
async fn held_outcome_across_reset_is_not_booked_into_new_epoch() {
    let (a, repo) = acct(Some(d("1")), "100000");
    let old = open(&a).await;
    a.book(line(1, true, 5, old)).await.unwrap();
    let owner = req(ResetReason::OwnerRequested);
    let new = a.reset(&owner, &Allow(repo.clone())).await.unwrap();
    assert_ne!(new, old);
    refuses(&a, line(1, true, 5, old), R::StaleEpoch).await;
    refuses(&a, line(2, false, 5, old), R::StaleEpoch).await;
    assert_eq!(repo.lines(1).len(), 1, "only the new opening line");
    assert_eq!(cash(&a).await, d("100000"));
    a.book(line(1, true, 5, new)).await.unwrap();
}

/// RISK-393-6: one id with both a buy and a sell line is refused, never netted to a quantity.
#[tokio::test]
async fn booked_qty_refuses_ref_id_with_both_sides() {
    let (a, _) = acct(Some(d("1")), "100000");
    let e = open(&a).await;
    a.book(line(5, true, 4, e)).await.unwrap();
    assert_eq!(a.booked_qty(5).await, Ok(4));
    a.book(line(5, false, 4, e)).await.unwrap();
    let mixed = Err(LedgerFault::Refused(R::MixedSides));
    assert_eq!(a.booked_qty(5).await, mixed);
    assert_eq!(a.booked_qty(6).await, Ok(0));
}
