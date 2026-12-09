import { number, percent } from '../helper.ts';

// Three visible steps, then the muted token for anything beyond: the theme's own accent pair and its
// muted foreground, so webui / mcp / cli read as three surfaces without a fourth colour being invented.
const SEGMENT_CLASSES = ['bg-accent', 'bg-accent-solid', 'bg-muted'];

const countOf = value => (typeof value === 'number' && Number.isFinite(value) ? value : 0);

const colourOf = index => SEGMENT_CLASSES[index] ?? 'bg-muted';

export default function SurfaceDistribution({ surfaces, total }) {
  const rows = (Array.isArray(surfaces) ? surfaces : [])
    .filter(entry => entry && typeof entry.surface === 'string')
    .map(entry => ({ surface: entry.surface, calls: countOf(entry.calls), share: entry.share }));
  const denominator = countOf(total);
  const empty = denominator <= 0 || rows.length === 0;
  // The bar hides its segments from assistive tech, so its label names every surface and its share.
  const label = rows
    .map(({ surface, calls, share }) => `${surface} ${percent(share)} of ${number(denominator)} calls, ${number(calls)} calls`)
    .join('; ');

  return (
    <section aria-labelledby="telemetry-surfaces" class="grid min-w-0 gap-3">
      <div class="flex min-w-0 flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <h2 id="telemetry-surfaces" class="text-base font-semibold text-foreground">Surface Distribution</h2>
        <p class="text-xs text-muted">Execution share across client entry points</p>
      </div>
      {empty ? (
        <p class="text-sm text-muted">No execution events in this window.</p>
      ) : (
        <>
          <div role="img" aria-label={label} class="flex h-2.5 w-full overflow-hidden rounded-full bg-control">
            {rows.map(({ surface, calls }, index) => (
              <span
                key={`${surface}-${index}`}
                class={`h-full ${colourOf(index)}`}
                style={{ width: `${(calls / denominator) * 100}%` }}
              />
            ))}
          </div>
          <ul class="flex min-w-0 flex-wrap gap-x-4 gap-y-1 text-xs text-muted">
            {rows.map(({ surface, calls, share }, index) => (
              <li key={`${surface}-${index}`} class="flex items-center gap-1.5">
                <span aria-hidden="true" class={`size-2 shrink-0 rounded-full ${colourOf(index)}`} />
                <span class="text-foreground">{surface}</span>
                <span class="font-mono">{percent(share)}</span>
                <span>({number(calls)})</span>
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}
