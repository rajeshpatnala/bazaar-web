import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { ReviewOrderDialog } from "../orders/ReviewOrderDialog";
import { Button } from "../../shared/ui/Button";
import { Card } from "../../shared/ui/Card";
import { Disclosure } from "../../shared/ui/Disclosure";
import { Money } from "../../shared/ui/Money";
import { EmptyView, ErrorView, LoadingView } from "../../shared/ui/StateViews";
import { formatIstIso } from "../../shared/lib/format-ist";
import { Tag } from "../../shared/ui/Tag";
import { ideasQuery } from "./queries";
import type { Idea } from "./types";

export function IdeaCard({ idea, action }: { idea: Idea; action?: React.ReactNode }) {
  const titleId = `idea-${idea.id}`;
  return (
    <Card labelledBy={titleId}>
      <h3 id={titleId}>
        {idea.symbol}{" "}
        <Tag tone={idea.side === "buy" ? "buy" : "sell"}>
          {idea.side === "buy" ? "Buy" : "Sell"}
        </Tag>
      </h3>
      <div>
        {idea.low_evidence && <Tag tone="warn">Low evidence</Tag>} <Tag>Market: {idea.regime}</Tag>{" "}
        {idea.data_delayed && <Tag tone="warn">Data delayed</Tag>}
      </div>
      {idea.blocked && (
        <p>
          <Tag tone="warn">Blocked</Tag> {idea.blocked.reason} (rule {idea.blocked.rule})
        </p>
      )}
      <dl className="idea-figures">
        {idea.max_loss !== null && !idea.blocked && (
          <>
            <dt>Max loss</dt>
            <dd>
              <Money value={idea.max_loss} />
            </dd>
          </>
        )}
        <dt>Entry</dt>
        <dd>
          <Money value={idea.entry} />
        </dd>
        <dt>Stop</dt>
        <dd>
          <Money value={idea.stop} />
        </dd>
        <dt>Target</dt>
        <dd>
          <Money value={idea.target} />
        </dd>
        {idea.quantity !== null && !idea.blocked && (
          <>
            <dt>Quantity</dt>
            <dd>{idea.quantity} shares</dd>
          </>
        )}
      </dl>
      <Disclosure summary="Why this idea?">
        <ul>
          {idea.why.map((w, n) => (
            <li key={`${idea.id}-${n}`}>{w}</li>
          ))}
        </ul>
      </Disclosure>
      {action}
    </Card>
  );
}

function UnavailablePanel({ code, reason }: { code: string; reason: string }) {
  const login = code === "kite_login_required";
  return (
    <div className="ui-state" role="status">
      <h2 className="ui-state-title">
        {login ? "Login required" : "Ideas are not available right now"}
      </h2>
      {login && <p>Log in to Kite again to see today's ideas.</p>}
      <p>{reason}</p>
    </div>
  );
}

export function IdeasPage() {
  const q = useQuery(ideasQuery);
  const client = useQueryClient();
  const [reviewing, setReviewing] = useState<string | null>(null);
  // Looked up in the latest answer at click time: an idea that is now blocked or gone opens nothing.
  const review = (id: string) => {
    const latest = client.getQueryData(ideasQuery.queryKey);
    const idea = latest?.ideas.find((i) => i.id === id);
    if (idea && !idea.blocked) setReviewing(id);
  };
  const unavailable = q.data?.unavailable ?? null;
  const anyDelayed = q.data?.ideas.some((i) => i.data_delayed) ?? false;
  return (
    <section>
      <h2>Ideas to consider today</h2>
      <p className="lbl">
        These are suggestions to review, not forecasts. Any of them can lose money.
      </p>
      {q.data && <p className="lbl">As of {formatIstIso(q.data.as_of)}</p>}
      {q.isPending && <LoadingView label="Loading ideas..." />}
      {q.isError && <ErrorView message="Could not load ideas." onRetry={() => void q.refetch()} />}
      {anyDelayed && (
        <p className="lbl">Some prices are delayed, so these figures may be out of date.</p>
      )}
      {unavailable && <UnavailablePanel code={unavailable.code} reason={unavailable.reason} />}
      {q.data && !unavailable && q.data.ideas.length === 0 && (
        <EmptyView title="No high-quality setups today">
          Nothing met the checks. Waiting is a fine choice.
        </EmptyView>
      )}
      {!unavailable &&
        q.data?.ideas.map((i) => (
          <IdeaCard
            key={i.id}
            idea={i}
            action={
              i.blocked ? undefined : (
                <Button variant="ghost" onClick={() => review(i.id)}>
                  Review paper order
                </Button>
              )
            }
          />
        ))}
      {reviewing && <ReviewOrderDialog ideaId={reviewing} onClose={() => setReviewing(null)} />}
    </section>
  );
}
