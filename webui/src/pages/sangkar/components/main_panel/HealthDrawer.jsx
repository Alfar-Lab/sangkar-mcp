import { X } from 'lucide-preact';
import { useRef, useState } from 'preact/hooks';
import { graphSymbol } from '../../helper.ts';
import { cyclesForAudit, instabilityText, isGraphHealth, isOrphanPage, orphanMatches } from '../../health.ts';

// The health drawer: one disclosure over the canvas for the census the server already published —
// dependency cycles, the coupled hubs and the orphan candidates. It fetches nothing and holds no
// payload: `health`, the orphan `orphans` page, their states, the search `query` and the active tab
// are the only state it reads, and every click leaves through `onQuery`, `onPage`, `onSelect`,
// `onHighlight` or `onClose`. A capped answer says so in words, an absent number is the house dash
// rather than a 0 that would read as a measurement, and no row signals by colour alone.

const DASH = '—';
// The same member cap the route applies (`limits.members_per_cycle`); a longer payload is still cut here.
const MEMBER_ROWS = 12;
const TITLE_ID = 'health-drawer-title';

// The three views. Ids are fixed strings, not generated, because the tab and its panel have to name
// each other in `aria-controls`/`aria-labelledby` on every render.
const TABS = Object.freeze([
  { key: 'cycles', label: 'Cycles', tabId: 'health-tab-cycles', panelId: 'health-panel-cycles' },
  { key: 'hubs', label: 'Hubs', tabId: 'health-tab-hubs', panelId: 'health-panel-hubs' },
  { key: 'orphans', label: 'Orphans', tabId: 'health-tab-orphans', panelId: 'health-panel-orphans' },
]);

const DRAWER = 'absolute inset-y-0 right-0 z-20 w-[22rem] max-w-[90%] overflow-y-auto border-l border-border bg-panel';
// The heading sticks inside the scroller so the close control stays reachable on a long list.
const HEADER = 'sticky top-0 z-10 flex min-w-0 items-center gap-1 border-b border-border bg-panel px-3 py-1.5';
const CLOSE_BUTTON = 'inline-flex min-h-6 min-w-6 shrink-0 items-center justify-center rounded text-muted hover:bg-hover hover:text-foreground';
const TABLIST = 'flex flex-wrap items-center gap-1 border-b border-border px-3 py-1';
const TAB = 'dashboard-tab px-2 text-xs';
const TAB_SELECTED = TAB + ' border-border bg-accent-soft text-accent';
const BODY = 'grid gap-2 px-3 py-2';
const PARTIAL = 'rounded border border-warning-soft bg-warning-soft px-2 py-1 text-[11px] text-warning';
// The census caption sits between the tab strip and the padded body, so it carries its own inset.
const NOTICE = PARTIAL + ' mx-3 my-1.5';
const CAPTION = 'font-mono text-[11px] text-muted';
const EMPTY = 'text-xs text-muted';
const MESSAGE = 'text-[11px] text-muted';
const ALERT = 'text-[11px] text-danger';
const LIST = 'grid gap-1.5';
const MEMBERS = 'grid gap-0.5';
const CARD = 'grid gap-1 rounded border border-border bg-surface p-1.5';
const CYCLE_BUTTON = 'flex w-full min-w-0 items-center gap-1.5 rounded px-0.5 py-0.5 text-left font-mono text-[11px] text-foreground hover:bg-hover';
const CROSS_FILE = 'shrink-0 rounded bg-warning-soft px-1 py-0.5 text-[10px] text-warning';
const HINT = 'ml-auto shrink-0 text-[10px] text-subtle';
const MEMBER_BUTTON = 'flex w-full min-w-0 items-baseline gap-1.5 rounded px-0.5 py-0.5 text-left font-mono text-[11px] text-accent hover:bg-hover hover:underline';
const ROW_BUTTON = 'grid w-full min-w-0 gap-0.5 rounded px-1 py-0.5 text-left hover:bg-hover';
const ROW_NAME = 'min-w-0 truncate font-mono text-[11px] text-accent';
const ROW_FACTS = 'flex min-w-0 items-baseline gap-x-2 font-mono text-[10px] text-subtle';
const SEARCH = 'dashboard-control w-full px-2';
const PAGE_BUTTON = 'dashboard-control px-2 text-xs';
const FOOTER = 'border-t border-border pt-1 text-[10px] text-subtle';

// `health.ts` keeps this rule private; the drawer needs it for the integers its sentences quote.
const count = value => (Number.isInteger(value) ? String(value) : DASH);
const plural = (value, one, many) => (value === 1 ? one : many);
// A `gte` relation is a lower bound the payload could not close; the number is quoted with that hedge.
const relationCount = (value, relation) => (relation === 'gte' ? `at least ${count(value)}` : count(value));
// `path:line`, or the path alone when the publish left the line null — never a `:null`.
const located = row => (typeof row?.path !== 'string' || row.path === '' ? DASH
  : Number.isInteger(row.start_line) ? `${row.path}:${row.start_line}` : row.path);
// An orphan spans a range; a one-line row reads better as a single line than as `7-7`.
const spanned = row => (typeof row?.path !== 'string' || row.path === '' ? DASH
  : !Number.isInteger(row.start_line) ? row.path
    : Number.isInteger(row.end_line) && row.end_line > row.start_line
      ? `${row.path}:${row.start_line}-${row.end_line}`
      : `${row.path}:${row.start_line}`);

// A short list beside a capped total reads as the whole answer unless the census says otherwise. Both
// hedges the payload carries — a truncated blast graph and a `gte` relation — are spelled out here.
function partialNotes(health) {
  const notes = [];
  const blast = health.basis.blast;
  if (blast.complete === false) {
    notes.push(`the blast graph stopped at ${count(blast.nodes)} nodes and ${count(blast.edges)} edges, so degrees and blast sizes are lower bounds`);
  }
  for (const [key, label] of [['cycles', 'cycle'], ['hubs', 'hub'], ['orphans', 'orphan candidate']]) {
    if (health.relations[key] !== 'gte') continue;
    notes.push(`at least ${count(health.totals[key])} ${label}${health.totals[key] === 1 ? '' : 's'}`);
  }
  return notes;
}

// An empty list under a `gte` relation is empty over the part of the graph the census could read, not
// over the publish — the sentence changes with it so the absence is never stronger than the data.
const emptyCycle = relation => (relation === 'gte'
  ? 'No dependency cycle in the part of the graph the census could read.'
  : 'No dependency cycle in this publish.');

export default function HealthDrawer({ open, health, state, error, orphans, orphansState, query, onQuery, onPage, onSelect, onHighlight, onClose }) {
  // Which view is open. It is view state, not data: a re-render, a new payload or a keystroke in the
  // search box must not send the reader back to Cycles.
  const [active, setActive] = useState('cycles');
  // The tab buttons, for the focus the roving tabIndex alone does not move.
  const tabRefs = useRef({});
  // A disclosure, not a modal: closed means unmounted, and nothing behind it is trapped or hidden. The
  // host mounts this only while its toggle is open; the guard keeps a stray mount from drawing.
  if (!open) return null;

  // The host validates before it stores, but a payload that does not match the published shape must
  // degrade to one sentence instead of throwing on a field the layout below reads.
  const census = isGraphHealth(health) ? health : null;
  const page = isOrphanPage(orphans) ? orphans : null;
  const needle = typeof query === 'string' ? query : '';
  const trimmed = needle.trim();

  // Arrow keys and Home/End move the selection, and the focus follows it so the next key lands on the
  // tab that is now selected.
  function moveTab(event) {
    const at = TABS.findIndex(tab => tab.key === active);
    const step = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
    const target = step === 0
      ? (event.key === 'Home' ? TABS[0] : event.key === 'End' ? TABS[TABS.length - 1] : null)
      : TABS[(at + step + TABS.length) % TABS.length];
    if (!target) return;
    event.preventDefault();
    setActive(target.key);
    tabRefs.current[target.key]?.focus();
  }

  // The one line that stands in for the census before it lands or after it failed. `missing` is the
  // host's 409, `error` carries its message, and `idle` is only reachable before the first request.
  function censusMessage() {
    if (state === 'loading') return <p role="status" class={MESSAGE}>Loading the health census…</p>;
    if (state === 'missing') {
      return <p role="status" class={MESSAGE}>{typeof error === 'string' && error !== '' ? error : 'No published index for this project.'}</p>;
    }
    if (state === 'error') {
      return <p role="alert" class={ALERT}>{`Health census unavailable: ${typeof error === 'string' && error !== '' ? error : 'the request failed'}.`}</p>;
    }
    if (state === 'ready') return <p role="alert" class={ALERT}>Health census unavailable: the payload did not match the published shape.</p>;
    return <p role="status" class={MESSAGE}>The health census has not been requested yet.</p>;
  }

  // Every row opens its symbol and asks the canvas to frame it: the page owns the selection, `intent` is
  // the drawer's only way to move the camera, and the host stamps its `seq`.
  function selectRow(row, kind) {
    onSelect(graphSymbol(row));
    onHighlight({ kind, ids: [row.id], label: row.qn });
  }

  const partial = census === null ? [] : partialNotes(census);
  const rows = page === null ? [] : page.items.filter(item => orphanMatches(item, needle));
  const orphanMessage = () => {
    if (orphansState === 'loading') return <p role="status" class={MESSAGE}>Loading orphan candidates…</p>;
    if (orphansState === 'missing') {
      return <p role="status" class={MESSAGE}>{typeof error === 'string' && error !== '' ? error : 'No published index for this project.'}</p>;
    }
    if (orphansState === 'error') return <p role="alert" class={ALERT}>Orphan candidates unavailable.</p>;
    if (orphansState === 'ready') return <p role="alert" class={ALERT}>Orphan candidates unavailable: the payload did not match the published shape.</p>;
    return <p role="status" class={MESSAGE}>Orphan candidates have not been requested yet.</p>;
  };

  return (
    <section id="health-drawer" data-slot="health-drawer" role="region" aria-labelledby={TITLE_ID} class={DRAWER}>
      <div class={HEADER}>
        <h2 id={TITLE_ID} class="min-w-0 flex-1 truncate text-sm font-semibold text-foreground">Health</h2>
        <button type="button" class={CLOSE_BUTTON} aria-label="Close health" title="Close the health drawer" onClick={onClose}>
          <X aria-hidden="true" class="size-3.5" />
        </button>
      </div>
      {census === null ? <div class={BODY}>{censusMessage()}</div> : (
        <>
          <div role="tablist" aria-label="Health views" class={TABLIST} onKeyDown={moveTab}>
            {TABS.map(tab => (
              <button key={tab.key} ref={element => { tabRefs.current[tab.key] = element; }} type="button" role="tab"
                id={tab.tabId} aria-selected={active === tab.key} aria-controls={tab.panelId}
                tabIndex={active === tab.key ? 0 : -1} class={active === tab.key ? TAB_SELECTED : TAB}
                onClick={() => setActive(tab.key)}>{tab.label}</button>
            ))}
          </div>
          {partial.length > 0 && (
            <p class={NOTICE} role="note">{`Partial census: ${partial.join('; ')}.`}</p>
          )}
          <div class={BODY}>
            <div id={TABS[0].panelId} role="tabpanel" aria-labelledby={TABS[0].tabId} hidden={active !== 'cycles'}
              class={active === 'cycles' ? 'grid min-w-0 gap-2' : 'min-w-0'}>
              {census.cycles.length === 0
                ? <p class={EMPTY}>{emptyCycle(census.relations.cycles)}</p>
                : (
                  <>
                    <p class={CAPTION}>
                      {`${relationCount(census.totals.cycles, census.relations.cycles)} ${plural(census.totals.cycles, 'cycle', 'cycles')}`
                        + ` · ${count(census.totals.cycle_nodes)} symbols in cycles`}
                    </p>
                    <ul class={LIST} aria-label="Dependency cycles">
                      {cyclesForAudit(census.cycles).map(cycle => {
                        const shown = cycle.members.slice(0, MEMBER_ROWS);
                        // A component of one is a self-call; it says so in words, never in colour alone.
                        const size = cycle.size === 1 ? 'recursive' : `cycle of ${count(cycle.size)}`;
                        return (
                          <li key={cycle.scc_id}>
                            <div class={CARD}>
                              <button type="button" class={CYCLE_BUTTON}
                                title={`scc ${cycle.scc_id} · highlight and frame the component`}
                                onClick={() => onHighlight({
                                  kind: 'cycle',
                                  ids: cycle.members.map(member => member.id),
                                  label: `Cycle of ${count(cycle.size)} ${plural(cycle.size, 'symbol', 'symbols')}`,
                                })}>
                                <span>{size}</span>{' '}
                                {cycle.crosses_files && <span class={CROSS_FILE}>cross-file</span>}
                                {' '}<span class={HINT}>highlight</span>
                              </button>
                              {shown.length > 0 && (
                                <ul class={MEMBERS} aria-label={`Members of the ${size}`}>
                                  {shown.map(member => (
                                    <li key={member.id} class="min-w-0">
                                      <button type="button" class={MEMBER_BUTTON}
                                        title={`${member.kind} ${member.qn} · ${located(member)}`}
                                        onClick={() => onSelect(graphSymbol(member))}>
                                        <span class="shrink-0 text-subtle">{member.kind}</span>{' '}
                                        <span class="min-w-0 flex-1 truncate">{member.qn}</span>{' '}
                                        <span class="shrink-0 text-muted">{located(member)}</span>
                                      </button>
                                    </li>
                                  ))}
                                </ul>
                              )}
                              {(cycle.members_truncated || cycle.members.length > shown.length) && (
                                <p class="text-[11px] text-subtle">
                                  {`${count(shown.length)} of ${count(cycle.size)} members listed — the rest are capped by the server.`}
                                </p>
                              )}
                            </div>
                          </li>
                        );
                      })}
                    </ul>
                  </>
                )}
            </div>
            <div id={TABS[1].panelId} role="tabpanel" aria-labelledby={TABS[1].tabId} hidden={active !== 'hubs'}
              class={active === 'hubs' ? 'grid min-w-0 gap-2' : 'min-w-0'}>
              {census.hubs.length === 0
                ? (
                  <p class={EMPTY}>
                    {census.relations.hubs === 'gte'
                      ? 'No hub in the part of the graph the census could read.'
                      : 'No hub at the published fan-in and instability bounds.'}
                  </p>
                )
                : (
                  <>
                    <p class={CAPTION}>
                      {`${relationCount(census.totals.hubs, census.relations.hubs)} ${plural(census.totals.hubs, 'hub', 'hubs')}`
                        + ` · Ca ≥ ${count(census.basis.hub_filter.min_fan_in)} and I ≤ ${census.basis.hub_filter.max_instability}`}
                    </p>
                    <ul class={LIST} aria-label="Coupled hubs">
                      {census.hubs.map(hub => {
                        const coupling = instabilityText(hub);
                        return (
                          <li key={hub.id} class="min-w-0">
                            <button type="button" class={ROW_BUTTON}
                              title={`${hub.kind} ${hub.qn} · I ${coupling.text} (${coupling.basis}) · ${count(hub.blast_size)} in its blast radius`}
                              onClick={() => selectRow(hub, 'hub')}>
                              <span class="flex min-w-0 items-baseline gap-1.5">
                                <span class={ROW_NAME + ' flex-1'}>{hub.qn}</span>{' '}
                                <span class="shrink-0 font-mono text-[11px] text-foreground" title={`I = Ce / (Ca + Ce) · ${coupling.basis}`}>
                                  {`I ${coupling.text}`}
                                </span>
                              </span>
                              <span class={ROW_FACTS}>
                                <span class="shrink-0">{hub.kind}</span>{' '}
                                <span class="shrink-0">{`Ca ${count(hub.ca)}`}</span>{' '}
                                <span class="shrink-0">{`blast ${count(hub.blast_size)}`}</span>{' '}
                                <span class="min-w-0 flex-1 truncate text-right">{located(hub)}</span>
                              </span>
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  </>
                )}
            </div>
            <div id={TABS[2].panelId} role="tabpanel" aria-labelledby={TABS[2].tabId} hidden={active !== 'orphans'}
              class={active === 'orphans' ? 'grid min-w-0 gap-2' : 'min-w-0'}>
              <label class="grid gap-1">
                <span class="sr-only">Filter orphan candidates</span>
                <input type="search" class={SEARCH} placeholder="Filter orphan candidates" value={needle}
                  onInput={event => onQuery(event.currentTarget.value)} />
              </label>
              {page === null ? orphanMessage() : (
                <>
                  <p class={CAPTION} aria-live="polite">
                    {`${relationCount(page.total, page.relation)} ${plural(page.total, 'orphan candidate', 'orphan candidates')}`
                      + (trimmed === '' ? '' : ` matching "${trimmed}"`)
                      + ` · ${count(rows.length)} shown`}
                  </p>
                  {page.relation === 'gte' && (
                    <p class={PARTIAL}>
                      {`Partial: the scan stopped at ${count(census.limits.orphan_candidates)} candidates, so this total is a lower bound.`}
                    </p>
                  )}
                  {rows.length === 0
                    ? (
                      <p class={EMPTY}>
                        {trimmed === ''
                          ? 'No orphan candidate in the part of the graph the server scanned.'
                          : `No orphan candidate matches "${trimmed}".`}
                      </p>
                    )
                    : (
                      <ul class={LIST} aria-label="Orphan candidates">
                        {rows.map(row => (
                          <li key={row.id} class="min-w-0">
                            <button type="button" class={ROW_BUTTON} title={row.qn} onClick={() => selectRow(row, 'orphan')}>
                              <span class={ROW_NAME}>{row.qn}</span>{' '}
                              <span class={ROW_FACTS}>
                                <span class="shrink-0">{row.kind}</span>{' '}
                                <span class="min-w-0 flex-1 truncate text-right">{spanned(row)}</span>
                              </span>
                            </button>
                          </li>
                        ))}
                      </ul>
                    )}
                  <div class="flex items-center justify-between gap-1">
                    {/* No offset prop: the drawer knows the payload's `next` cursor and the start, and
                        nothing in between, so Previous reloads the first page and Next advances. */}
                    <button type="button" class={PAGE_BUTTON} title="Load the first page of orphan candidates"
                      onClick={() => onPage(null)}>Previous</button>
                    <button type="button" class={PAGE_BUTTON} title="Load the next page of orphan candidates"
                      disabled={page.next === null} onClick={() => onPage(page.next)}>Next</button>
                  </div>
                </>
              )}
            </div>
            <p class={FOOTER}>
              {`Cycles: ${census.basis.cycle_source} components · I = Ce / (Ca + Ce) · hubs: Ca ≥ ${count(census.basis.hub_filter.min_fan_in)}`
                + ` and I ≤ ${census.basis.hub_filter.max_instability} · schema ${census.basis.schema}`}
            </p>
          </div>
        </>
      )}
    </section>
  );
}
