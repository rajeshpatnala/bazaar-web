# Owner questions, merged (architect, 2026-12-04; owner Q31)

Merged from the questions in eight research papers (all under `.agents/research/`): `strategies/daily-strategist.md` (DS), `strategies/trader-playbook.md` (TP), `market-data/data-plan.md` (DP), `backtesting/backtest-plan.md` (BT), `live/live-trading-plan.md` (LT), `live/risk-readiness.md` (RR), `live/security-threats.md` (SEC), `design/daily-app-design.md` (AD).
Checked against `.agents/decisions.md` on 2026-12-04: none of these is decided there. Old-trade charges (question 4) was agreed in the roadmap but never written down as a decision, so it is asked again to record it.
20 questions; 4 needed now. Not investment, tax or legal advice; nothing here implies SEBI registration.

## Order

| # | Group | What it holds back | Sources |
|---|---|---|---|
| 1 | Needed now | How every strategy, test and report is judged | TP Q8, BT Q7 |
| 2 | Needed now | Which strategy the team builds and tests first | TP Q1, TP Q7, DS Q9 |
| 3 | Needed now | The whole data build (what is downloaded, from where, at what cost) | DS Q6, TP Q2, DP Q1, DP Q6 |
| 4 | Needed now | Whether practice results can pass the evidence bar soon | BT Q1 |
| 5 | Before data | First download size and the test set | DP Q2, DP Q3, BT Q2, BT Q3 |
| 6 | Before data | The results-date import and the "results while holding" rule | DS Q2, TP Q3, DP Q7, RR Q7 |
| 7 | Before testing strategies | Settings for weaker markets | DS Q4, TP Q4 |
| 8 | Before testing strategies | Automatic pauses for the account and for each strategy | DS Q7, DS Q8, BT Q6, RR Q6 |
| 9 | Before testing strategies | When approved buys are placed (practice fills) | DS Q1 |
| 10 | Before testing strategies | Position card choices (add to a winner or not) | DS Q3, AD O-B |
| 11 | Before live | First live size and the money Bazaar may use | TP Q5, RR Q1, RR Q3, LT Q5, LT Q9 |
| 12 | Before live | Live stop-loss design | LT Q4, RR Q5 |
| 13 | Before live | Which live orders are allowed | LT Q2, LT Q3, RR Q8, RR Q10 |
| 14 | Before live | Locking the hard limits and overrides | RR Q2, RR Q4 |
| 15 | Before live | New exposure limits | RR Q9, RR Q11 |
| 16 | Before live | The fixed internet address the broker requires | LT Q1, SEC Q4 |
| 17 | Before live | Where live runs and where broker keys are kept | SEC Q1, SEC Q3 |
| 18 | Before live | Live approval proof and restart behaviour | SEC Q2, SEC Q5 |
| 19 | Before live | Sharing the Zerodha account with your own trades | LT Q6, LT Q7 |
| 20 | Before live | The last checks before the first real order | LT Q8, LT Q10, SEC Q6 |

## Questions

### 1. Needed now
Question: Is year one about proving a rule-following process, compared with simply holding a Nifty 50 index fund, with "no trade" a valid outcome?
1. Agree; a strategy that passes but earns less than the index fund is shown plainly and watched. Consequence: honest reports, no income promise.
2. Agree, and any strategy that earns less than the index fund fails outright. Consequence: stricter; fewer strategies survive.
3. No, I want income targets. Consequence: the team cannot promise income; targets invite over-trading.
Recommended: 1 - at Rs 1 lakh a good strategy may earn a few thousand rupees a year after costs and tax, or nothing.

### 2. Needed now
Question: Which strategy should we test first?
1. Trend swing (already built), with the cheap month-end index test alongside. Consequence: fastest to first results.
2. Momentum ranking first. Consequence: best research behind it, but a large build and more data first.
3. Month-end index test only. Consequence: cheapest, but tests only one idea.
Recommended: 1 - and start momentum's data work now; drop insider-buying and park the results-drift idea until their data is sorted.
Papers differ: the strategist paper puts the month-end test then momentum next; the trader paper ranks our 3-stock momentum version third, because the research behind it uses 30 stocks.

### 3. Needed now
Question: Where should daily prices come from, and do you accept the Rs 500 a month Zerodha data fee?
1. Pay the Zerodha data fee now; the app downloads each evening while you are logged in. Consequence: automatic, reliable, Rs 6,000 a year.
2. Free exchange files you download in the browser each evening; the app imports them; pay only when live prices are needed. Consequence: free, about 5 minutes of your time a day.
3. The app downloads the exchange's website files itself. Consequence: the exchange's terms forbid this without written permission.
Recommended: 1 - and send the exchange a short email asking whether using its end-of-day data in our calculations needs their agreement; the team cannot judge that legal point.
Papers differ: the data paper recommends 1 (with your own downloaded exchange files later for cross-checks); the trader paper recommends 2 because the fee is a large share of any edge at Rs 1 lakh, unless practice approvals need live prices; the strategist paper recommends an automatic download from an official source.

### 4. Needed now
Question: When testing on old trades, may today's charge rates stand in for the old ones, counting for practice only?
1. Yes, labelled approximate, practice only, written down; live stays strict. Consequence: practice can start soon.
2. No, find the official old rates first. Consequence: slower start.
3. Both: 1 now, 2 before any real money. Consequence: quick start and strict live.
Recommended: 3 - you agreed to 1 earlier; this records it and keeps live strict. Such a test must also pass with doubled slippage.

### 5. Before data
Question: How many stocks and how many years of daily prices should we download and test on?
1. Nifty 50, 6 years. Consequence: smallest; enough for the main test.
2. Nifty 100, 10 years. Consequence: a few seconds more; covers more market types, including 2020.
3. Nifty 500, 10 years. Consequence: needed only once momentum ranking is built.
Recommended: 2 - download 10 years of the Nifty 100; tests may start on the Nifty 50.
Papers differ: the data paper recommends Nifty 100 and 10 years; the backtest paper recommends Nifty 50 first and 6 years (10 for the index test).

### 6. Before data
Question: When a company we hold is about to announce results, what happens, and will you check those dates weekly?
1. Sell the day before; you export results dates once a week (about 5 minutes) and the app warns. Consequence: avoids the biggest price jumps.
2. Hold with a warning; you still check dates weekly. Consequence: one results jump can cost 3-4 times the planned loss.
3. No date checks; the app only says "results dates not checked". Consequence: the biggest jump risk goes unwatched.
Recommended: 1 - for every strategy except one built around results; papers agree.

### 7. Before testing strategies
Question: When the market is weaker, should the app take fewer trades or smaller trades?
1. Fewer: at most 2 open, 1 new a day, normal Rs 1,000 risk. Consequence: fewer false signals.
2. Smaller: Rs 500 risk each and 1 new a day. Consequence: smaller losses and gains.
Recommended: 1 - the stops already shrink positions in jumpy markets.
Papers differ: the strategist paper recommends 2; the trader paper recommends 1. Both are stricter than today and need new settings.

### 8. Before testing strategies
Question: Should the app pause new buys by itself when the account falls 10% or a strategy fails its checks?
1. Yes, automatically, and tell you; at 15% down, live goes back to practice. It never sells. Consequence: losses stop growing while you review.
2. Pause at 10% only, no strategy pauses. Consequence: a failing strategy keeps trading.
3. Only suggest; you decide. Consequence: depends on you acting.
Recommended: 1 - papers agree on the pause; only the risk review adds the 15% step.

### 9. Before testing strategies
Question: When should approved buys be placed?
1. Right at the open. Consequence: prices jump most then.
2. After the first few minutes settle (length set by you). Consequence: a fresh-price check before buying.
3. As an order left overnight. Consequence: no fresh-price check.
Recommended: 2.

### 10. Before testing strategies
Question: Should the app ever suggest buying more of a share that is already rising?
1. Never for now; each position offers Hold, Sell and Raise stop. Consequence: simple rules to judge.
2. Allowed later, under strict rules, after about 50-100 closed practice trades. Consequence: decided on evidence.
Recommended: 1 - revisit after enough closed practice trades.

### 11. Before live
Question: How big should the first real-money trades be, and how much money may the app use?
1. A fixed amount set below your balance; half size (Rs 500 risk), at most 2 open and 1 new a day, for the first 20 sessions. Consequence: small, slow start.
2. A smaller live account (Rs 25,000) with the same percentages. Consequence: costs eat a quarter of each trade's risk; most trades size to zero.
3. Full size from day one. Consequence: real fills are worse than practice ones; bigger early mistakes.
Recommended: 1.
Papers differ: the trader paper says 2 positions for the first 30 trades; the risk review says 20 sessions and 2% total open risk; the live plan instead proposes Rs 5,000 per order, Rs 10,000 a day and a Rs 500 daily loss stop for two weeks.

### 12. Before live
Question: With real money, how should the stop-loss protect a position?
1. An alarm plus a ready sale you approve; you stay at the Mac. Consequence: nothing protects you if you are away.
2. Also a standing stop order at Zerodha after each buy, checked each morning. Consequence: protection when away; on a large gap it may not fill.
3. The app sells on its own. Consequence: breaks the rule that you approve every order.
Recommended: 2 - never rely on the app alone; confirm Zerodha's gap behaviour first.
Papers differ: the live plan recommends 1 for the first two weeks, then decide on 2; the risk review says 2 from day one; the trader paper notes Zerodha's stop triggers once and is not retried.

### 13. Before live
Question: Which real-money orders are allowed at first?
1. Delivery stocks, buy-first only, limit orders at a fresh price; our own order caps never block a sale. Consequence: no surprise fills.
2. Also same-day trades. Consequence: adds Zerodha's forced end-of-day selling.
3. Also option spreads. Consequence: not tested at all yet.
Recommended: 1 - until the readiness bar is met again for anything else.

### 14. Before live
Question: How firmly should the hard limits be locked, and may you override rules in the first live weeks?
1. Limits built into the program (a change needs code and a written record); no overrides for the first 20 sessions. Consequence: no limit can be raised after a bad day.
2. Limits in the settings file, checked at start; overrides as in practice. Consequence: easier to change.
3. As today: one text edit. Consequence: a limit you can raise in a text editor is not a limit.
Recommended: 1.

### 15. Before live
Question: Should there be new limits on how much money is invested at once?
1. At most 60% invested; a 10% market drop may not cost over Rs 5,000; one sector at most 30% of the money invested. Consequence: binds when two of three holdings share a sector.
2. At most 75% invested only. Consequence: weaker protection against a gap.
3. No new limits. Consequence: a crash can hit every holding at once.
Recommended: 1.

### 16. Before live
Question: Zerodha needs a fixed internet address for orders. How should we get one?
1. A fixed address from your home internet provider. Consequence: orders stay on your Mac.
2. A rented server you control. Consequence: orders leave your Mac; the security review must be redone.
3. Stay on practice. Consequence: no live trading.
Recommended: 1 - after confirming the rule; never a third-party relay.

### 17. Before live
Question: Where should live trading run, and where are the Zerodha keys kept?
1. A separate Mac user only for trading, keys in the Mac's password keychain. Consequence: other apps and tools cannot reach them easily.
2. Your normal login, keys in files. Consequence: any bad program you run can use them.
3. A separate small machine. Consequence: safest, but you must keep it updated.
Recommended: 1 - or 3 if you will keep it updated.

### 18. Before live
Question: What extra proof should a real-money approval need, and what if the app restarts before sending it?
1. A live passphrase on each approval; after a restart you approve again. Consequence: a slower approval, no surprise orders.
2. Typed share name and quantity only; resume after restart. Consequence: not enough protection.
3. Touch ID or a passkey. Consequence: strongest, more work; can come later.
Recommended: 1 now, 3 later - stopping everything never needs the passphrase.

### 19. Before live
Question: May you trade by hand in the same Zerodha account, and what happens to real positions if we switch back to practice?
1. No hand trades in Bazaar's shares; any mismatch stops new buys; after switching back, you close real positions in Zerodha's app. Consequence: simplest, mismatches are caught.
2. Bazaar ignores trades it did not make and keeps an exits-only mode. Consequence: can hide a real mismatch; more to build.
Recommended: 1.

### 20. Before live
Question: Before the first real order, will you ask Zerodha our written questions, run a five-day watch-only week, and have a trusted person review the code?
1. All three. Consequence: about a week more; catches surprises before money moves.
2. Watch-only week only. Consequence: broker answers and outside review missing.
3. Skip all. Consequence: first real order is also the first real test.
Recommended: 1 - one outside human review before the first real order.

## We will assume this unless you object
- Insider-buying data waits until a study shows enough events; the results-drift idea is parked.
- No 15-minute or 1-minute prices for now; every strategy uses daily prices.
- The app starts when you log in to the Mac, downloads each evening while you are logged in, and catches up anything missed; a scheduled wake is optional.
- During market hours the app only alerts (stop crossed, loss limit, data down); decisions are made in the evening.
- Alerts show in the app and as Mac notifications from the open browser tab; phone messages are asked about later.
- Your evening review is after the exchange's end-of-day files are out, with next morning as the fallback.
- If you keep a share the app proposed selling, it asks for a short reason and shows it in the weekly review.
- A skipped weekly review shows a reminder until done.
- The ideas list shows only as many ideas as free slots; the rest sit under "show more".
- No AI model runs inside the app; it would make decisions impossible to replay.
- Strategies are judged across all shares together, with a note where a share had few trades.
- The latest 12 months of prices stay sealed for one final test.
- The "small settings change" and bad-luck checks only warn until built and reviewed, then they can fail a strategy.
- You start re-tests (quarterly and when the app asks).
- Reports show an estimated tax beside results; ask a CA about your own case.
- Backups: Time Machine plus the app's own weekly backup, since old price versions cannot be downloaded again.
