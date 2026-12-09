import { deltaPercent } from '../helper.ts';
import KpiCards from './KpiCards.jsx';
import SurfaceDistribution from './SurfaceDistribution.jsx';
import BreakdownTable from './BreakdownTable.jsx';
import DetailPanels from './DetailPanels.jsx';
import EventsTable from './EventsTable.jsx';

// The `since` presets the page offers, and the day count each one names. A window that is not one of
// them (a `YYYY-MM-DD` start) falls back to the default preset's length.
const WINDOW_DAYS = { '1d': 1, '7d': 7, '30d': 30 };
const DEFAULT_DAYS = 7;

export default function Snapshot({ snapshot, comparison, now }) {
  const { report, recording_enabled: recording } = snapshot;
  const { totals, execution_summary: executionSummary } = report;
  const since = report.window?.since;
  const summary = executionSummary ?? {};
  const records = typeof totals?.records === 'number' ? totals.records : 0;
  const current = totals?.execution_records;
  // The page fetched the doubled window, which contains this one: the previous period is the
  // difference. A missing comparison leaves the previous count unknown rather than zero.
  const previous = typeof comparison === 'number' && Number.isFinite(comparison)
    ? comparison - (typeof current === 'number' && Number.isFinite(current) ? current : 0)
    : null;
  const delta = deltaPercent(current, previous);
  const days = WINDOW_DAYS[since] ?? DEFAULT_DAYS;

  return (
    <div class="grid min-w-0 gap-6">
      {!recording && (
        <p class="rounded-md border border-warning/40 bg-warning-soft p-3 text-sm text-warning">
          Recording is off. Existing records in this window are shown; new calls are not recorded.
        </p>
      )}
      {records === 0 ? (
        <p class="text-sm text-muted">
          No telemetry records in this window.{recording ? ' Calls to this project will appear here.' : ''}
        </p>
      ) : null}

      <KpiCards summary={summary} totals={totals} delta={delta} days={days} now={now} />
      <SurfaceDistribution surfaces={summary.surfaces} total={summary.calls} />
      <BreakdownTable functions={summary.functions} />
      <DetailPanels report={report} />
      <EventsTable executions={report.executions} total={totals?.execution_records} now={now} />
    </div>
  );
}
