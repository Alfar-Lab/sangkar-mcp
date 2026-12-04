import { useEffect, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../../../../lib/helper.ts';
import {
  buildArguments,
  fieldsFromSchema,
  groupTools,
  initialValues,
  isEnvelope,
  payloadText,
  replayArguments,
} from '../../helper.ts';

const LABEL = 'text-[13px] font-semibold text-foreground';
const MUTED = 'text-[13px] text-muted';
const META = 'font-mono text-[11px] text-subtle wrap-anywhere';
const SELECT = 'dashboard-control w-full px-2';
const FIELDS = 'grid grid-cols-[repeat(auto-fit,minmax(min(100%,12rem),1fr))] gap-x-3 gap-y-2.5';
const ALERT = 'grid gap-1.5 rounded-md border p-2.5 text-[13px]';
const DANGER = 'border-danger bg-danger-soft text-danger';
const WARNING = 'border-warning bg-warning-soft text-warning';
const JSON_BLOCK = 'm-0 max-h-[22rem] overflow-auto whitespace-pre rounded-md border border-border bg-control p-2.5 font-mono text-[0.75rem] leading-[1.45]';

function transportError(error) {
  return { message: error.message, status: error.status, code: error.code };
}

export default function ToolWorkbenchComponent({ project, onIndexed, onIndexLock, requestedTool }) {
  const projectId = project?.id ?? null;
  const [catalog, setCatalog] = useState({ tools: [], loading: true, error: '' });
  const [toolName, setToolName] = useState('');
  const [values, setValues] = useState({});
  const [errors, setErrors] = useState({});
  const [confirmArgs, setConfirmArgs] = useState(null);
  const [run, setRun] = useState(null);
  const [format, setFormat] = useState('json');
  const inFlight = useRef(null);
  const primedSeq = useRef(null);

  const tool = catalog.tools.find(({ name }) => name === toolName);
  const fields = tool ? fieldsFromSchema(tool.inputSchema) : [];

  function chooseTool(name, tools = catalog.tools) {
    const next = tools.find(item => item.name === name);
    setToolName(name);
    setValues(next ? initialValues(fieldsFromSchema(next.inputSchema)) : {});
    setErrors({});
    setConfirmArgs(null);
  }

  useEffect(() => {
    const controller = new AbortController();
    api('/tools', { signal: controller.signal }).then(({ tools }) => {
      if (!Array.isArray(tools) || !tools.every(item =>
        typeof item?.name === 'string' && item.inputSchema && typeof item.inputSchema === 'object'
      )) {
        throw new Error('Invalid tool list');
      }
      setCatalog({ tools, loading: false, error: '' });
      chooseTool(tools[0]?.name ?? '', tools);
    }).catch(error => {
      if (!controller.signal.aborted) setCatalog({ tools: [], loading: false, error: error.message });
    });
    return () => controller.abort();
  }, []);

  // Workbench priming from the graph: selects the tool and fills paths from the symbol's file. Never runs it.
  useEffect(() => {
    if (!requestedTool || requestedTool.seq === primedSeq.current || !catalog.tools.length) return;
    if (!catalog.tools.some(item => item.name === requestedTool.name)) return;
    primedSeq.current = requestedTool.seq;
    chooseTool(requestedTool.name);
    if (requestedTool.name === 'impact' && requestedTool.symbol?.file) {
      setValues(previous => ({ ...previous, paths: requestedTool.symbol.file }));
    }
  }, [requestedTool, catalog.tools]);

  // A project switch discards its in-flight request, result, and pending index confirmation.
  useEffect(() => {
    setRun(null);
    setConfirmArgs(null);
    return () => {
      inFlight.current?.abort();
      inFlight.current = null;
    };
  }, [projectId]);

  async function send(name, args) {
    if (!projectId || inFlight.current) return;
    const controller = new AbortController();
    inFlight.current = controller;
    setRun({ status: 'pending', projectId, tool: name, args });
    setConfirmArgs(null);
    try {
      const answer = await api(projectPath(projectId, '/tools/' + name), {
        method: 'POST',
        body: args,
        signal: controller.signal,
      });
      if (controller.signal.aborted) return;
      if (!isEnvelope(answer?.envelope) || typeof answer.toon !== 'string') {
        throw new Error('Response is not a tool envelope.');
      }
      setRun({ status: 'done', projectId, tool: name, args, envelope: answer.envelope, toon: answer.toon });
      if (name === 'index') {
        if (answer.envelope.status === 'ok') onIndexed?.(projectId);
        else if (answer.envelope.error?.code === 'index_locked') onIndexLock?.(answer.envelope.error.message || answer.envelope.summary);
      }
    } catch (error) {
      if (controller.signal.aborted) return;
      setRun({ status: 'transport', projectId, tool: name, args, error: transportError(error) });
    } finally {
      if (inFlight.current === controller) inFlight.current = null;
    }
  }

  function onSubmit(event) {
    event.preventDefault();
    if (!tool || !projectId || inFlight.current || run?.status === 'pending') return;
    const built = buildArguments(fields, values);
    setErrors(built.errors ?? {});
    if (built.errors) return;
    if (tool.name === 'index') setConfirmArgs(built.args);
    else send(tool.name, built.args);
  }

  const busy = run?.status === 'pending';
  const advancedFields = toolName === 'impact' ? fields.filter(field => ['base', 'budget', 'cursor'].includes(field.name)) : [];
  const primaryFields = fields.filter(field => !advancedFields.includes(field));
  const renderField = field => (
    <Field key={field.name} field={field} value={values[field.name]} error={errors[field.name]} disabled={busy}
      onChange={value => setValues(previous => ({ ...previous, [field.name]: value }))} />
  );
  const replay = run?.status === 'done' && run.envelope.next
    ? replayArguments(run.args, run.envelope.next)
    : null;

  return (
    <section
      aria-labelledby="tool-console-title"
      data-slot="tool-console"
      class="grid h-full min-h-0 min-w-0 content-start gap-3 overflow-y-auto overscroll-contain rounded-lg border border-border bg-panel p-3.5 text-foreground"
    >
      <div class="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-1">
        <h2 id="tool-console-title" class="text-[0.9375rem] font-semibold text-foreground">MCP Tool Workbench</h2>
        {tool && <p class={META}>{catalog.tools.length} tools</p>}
      </div>
      {catalog.error && <p role="alert" class={`${ALERT} ${DANGER}`}>Could not load tools: {catalog.error}</p>}
      {catalog.loading && <p role="status" class={MUTED}>Loading tools…</p>}
      {tool && (
        <form class="grid gap-3" noValidate onSubmit={onSubmit}>
          <div class="grid gap-1">
            <label for="tool-select" class={LABEL}>Tool</label>
            <select
              id="tool-select"
              class={SELECT}
              value={tool.name}
              disabled={busy}
              onChange={event => chooseTool(event.currentTarget.value)}
            >
              {groupTools(catalog.tools).map(({ label, tools }) => (
                <optgroup key={label} label={label}>
                  {tools.map(({ name }) => <option key={name} value={name}>{name}</option>)}
                </optgroup>
              ))}
            </select>
            <p class={MUTED}>{tool.description}</p>
          </div>
          {primaryFields.length > 0 && <div class={FIELDS}>{primaryFields.map(renderField)}</div>}
          {advancedFields.length > 0 && (
            <details key={tool.name} open={advancedFields.some(field => errors[field.name]) || undefined}>
              <summary class="cursor-pointer text-xs text-muted">Advanced arguments</summary>
              <div class={`${FIELDS} mt-2`}>{advancedFields.map(renderField)}</div>
            </details>
          )}
          {!project && <p class={MUTED}>Select a project to run tools.</p>}
          {confirmArgs ? (
            <div role="alert" class={`${ALERT} ${WARNING}`}>
              <p>Index this registered project? Root: <span class={META}>{project.root}</span></p>
              <p>Indexing never registers or changes the repository registry.</p>
              <div class="flex flex-wrap gap-2">
                <button type="button" class="dashboard-control px-3" onClick={() => send('index', confirmArgs)}>
                  Confirm index
                </button>
                <button type="button" class="dashboard-control px-3" onClick={() => setConfirmArgs(null)}>
                  Cancel
                </button>
              </div>
            </div>
          ) : (
            <button
              type="submit"
              class="min-h-9 rounded-md border border-accent-border bg-accent-solid px-4 text-[0.875rem] font-semibold text-on-accent hover:brightness-[1.08] disabled:cursor-wait disabled:opacity-60"
              disabled={!project || busy}
            >
              {busy ? 'Running…' : `Run ${tool.name}`}
            </button>
          )}
        </form>
      )}
      {run && (
        <Outcome
          run={run}
          format={format}
          onFormat={setFormat}
          replay={replay}
          canContinue={run.projectId === projectId && !busy}
          onContinue={() => send(run.tool, replay)}
        />
      )}
    </section>
  );
}

function Field({ field, value, error, disabled, onChange }) {
  const id = `tool-field-${field.name}`;
  const errorId = `${id}-error`;
  const hintId = `${id}-hint`;
  const hint = [
    field.description,
    field.min !== undefined || field.max !== undefined
      ? `Range ${field.min ?? '…'} to ${field.max ?? '…'}.`
      : '',
    field.kind.endsWith('-list') ? 'Separate items with commas.' : '',
  ].filter(Boolean).join(' ');
  const describedBy = [hint && hintId, error && errorId].filter(Boolean).join(' ') || undefined;
  const name = `${field.name}${field.required ? ' (required)' : ''}`;
  const shared = { id, disabled, 'aria-invalid': error ? 'true' : undefined, 'aria-describedby': describedBy };
  const messages = (
    <>
      {hint && <p id={hintId} class={MUTED}>{hint}</p>}
      {error && <p id={errorId} class={`${ALERT} ${DANGER}`}>{error}</p>}
    </>
  );

  if (field.kind === 'boolean') {
    return (
      <div class="grid content-start gap-1">
        <label class="flex items-center gap-2 text-[13px]">
          <input {...shared} type="checkbox" checked={value === true} onChange={event => onChange(event.currentTarget.checked)} />
          {name}
        </label>
        {messages}
      </div>
    );
  }

  if (field.kind === 'enum-list') {
    return (
      <fieldset class="grid content-start gap-1" aria-describedby={describedBy} aria-invalid={shared['aria-invalid']} disabled={disabled}>
        <legend class={LABEL}>{name}</legend>
        {field.options.map(option => (
          <label key={option} class="flex items-center gap-2 text-[13px]">
            <input
              type="checkbox"
              value={option}
              checked={Array.isArray(value) && value.includes(option)}
              onChange={event => onChange(event.currentTarget.checked
                ? [...(value ?? []), option]
                : (value ?? []).filter(item => item !== option))}
            />
            {option}
          </label>
        ))}
        {messages}
      </fieldset>
    );
  }

  const label = <label for={id} class={LABEL}>{name}</label>;
  if (field.kind === 'enum') {
    return (
      <div class="grid content-start gap-1">
        {label}
        <select {...shared} class={SELECT} value={value} onChange={event => onChange(event.currentTarget.value)}>
          {!field.required && <option value="">Default</option>}
          {field.options.map(option => <option key={option} value={option}>{option}</option>)}
        </select>
        {messages}
      </div>
    );
  }

  const isNumber = field.kind === 'integer';
  return (
    <div class="grid content-start gap-1">
      {label}
      <input
        {...shared}
        class={SELECT}
        type={isNumber ? 'number' : 'text'}
        inputMode={isNumber ? 'numeric' : undefined}
        step={isNumber ? 1 : undefined}
        min={isNumber ? field.min : undefined}
        max={isNumber ? field.max : undefined}
        value={value}
        onInput={event => onChange(event.currentTarget.value)}
      />
      {messages}
    </div>
  );
}

function Outcome({ run, format, onFormat, replay, canContinue, onContinue }) {
  if (run.status === 'pending') {
    return <p role="status" class={MUTED}>Running {run.tool}…</p>;
  }
  if (run.status === 'transport') {
    const { message, status, code } = run.error;
    return (
      <div role="alert" class={`${ALERT} ${DANGER}`}>
        <p class="font-semibold">Request failed{status ? ` (HTTP ${status}${code ? `, ${code}` : ''})` : ''}</p>
        <p>{message}</p>
      </div>
    );
  }

  const { envelope } = run;
  const { error } = envelope;
  const text = format === 'toon' ? run.toon : payloadText(envelope.payload);
  return (
    <div class="grid content-start gap-2 border-t border-border pt-3 text-[13px]">
      <p class={MUTED}>
        <span class="font-semibold text-foreground">Status:</span> <code class="font-mono text-foreground">{envelope.status}</code>
        {envelope.read_status && (
          <> · {envelope.read_status.stale ? 'stale' : 'fresh'} · generation <code class={META}>{envelope.read_status.generation}</code></>
        )}
        {envelope.coverage && <> · coverage {envelope.coverage.complete ? 'complete' : 'partial'}</>}
        {envelope.truncated && <> · truncated ({envelope.truncation_reason ?? 'unknown'})</>}
      </p>
      <p>{envelope.summary}</p>
      {error && (
        <div role="alert" class={`${ALERT} ${DANGER}`}>
          <p class="font-semibold">{error.code}: {error.message}</p>
          {error.hint && <p>Hint: {error.hint}</p>}
          {error.retry_after_ms !== undefined && <p>Retry after {error.retry_after_ms} ms (not retried automatically).</p>}
        </div>
      )}
      {envelope.next_tools?.length > 0 && <p class={MUTED}>Next tools: {envelope.next_tools.join(', ')}</p>}
      {envelope.next && (
        <div class="grid gap-2">
          <p>Next cursor: <code class={META}>{envelope.next}</code></p>
          <p>Original arguments:</p>
          <pre class={JSON_BLOCK}>{payloadText(run.args)}</pre>
          <button type="button" class="dashboard-control w-fit px-3" disabled={!canContinue || !replay} onClick={onContinue}>
            Continue with cursor
          </button>
        </div>
      )}
      <div class="flex items-center justify-between gap-2">
        <p class={LABEL}>Output</p>
        <div class="inline-flex overflow-hidden rounded-md border border-border" role="group" aria-label="Output format">
          <button type="button" class="bg-control px-2 py-0.5 text-[0.75rem] text-muted aria-pressed:bg-accent-soft aria-pressed:font-semibold aria-pressed:text-accent" aria-pressed={format === 'json'} onClick={() => onFormat('json')}>JSON</button>
          <button type="button" class="bg-control px-2 py-0.5 text-[0.75rem] text-muted aria-pressed:bg-accent-soft aria-pressed:font-semibold aria-pressed:text-accent" aria-pressed={format === 'toon'} onClick={() => onFormat('toon')}>TOON</button>
        </div>
      </div>
      <pre class={JSON_BLOCK}>{text}</pre>
    </div>
  );
}
