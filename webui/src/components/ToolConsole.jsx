import { useEffect, useRef, useState } from 'preact/hooks';
import { api, projectPath } from '../api.js';
import {
  buildArguments,
  fieldsFromSchema,
  initialValues,
  isEnvelope,
  payloadText,
  replayArguments,
} from '../tool-form.js';

function transportError(error) {
  return { message: error.message, status: error.status, code: error.code };
}

export default function ToolConsole({ project, onIndexed }) {
  const projectId = project?.id ?? null;
  const [catalog, setCatalog] = useState({ tools: [], loading: true, error: '' });
  const [toolName, setToolName] = useState('');
  const [values, setValues] = useState({});
  const [errors, setErrors] = useState({});
  const [confirmArgs, setConfirmArgs] = useState(null);
  const [run, setRun] = useState(null);
  const inFlight = useRef(null);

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
      const envelope = await api(projectPath(projectId, '/tools/' + name), {
        method: 'POST',
        body: args,
        signal: controller.signal,
      });
      if (controller.signal.aborted) return;
      if (!isEnvelope(envelope)) throw new Error('Response is not a tool envelope.');
      setRun({ status: 'done', projectId, tool: name, args, envelope });
      if (name === 'index') onIndexed?.(projectId);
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
  const replay = run?.status === 'done' && run.envelope.next
    ? replayArguments(run.args, run.envelope.next)
    : null;

  return (
    <section aria-labelledby="tool-console-title" class="grid gap-5">
      <h2 id="tool-console-title" class="text-lg font-semibold text-slate-100">Tool console</h2>
      {catalog.error && <p role="alert" class="text-sm text-rose-300">Could not load tools: {catalog.error}</p>}
      {catalog.loading && <p role="status" class="text-sm text-slate-300">Loading tools…</p>}
      {tool && (
        <form class="grid gap-4" noValidate onSubmit={onSubmit}>
          <div class="grid gap-1">
            <label for="tool-select" class="text-sm font-semibold">Tool</label>
            <select
              id="tool-select"
              class="dashboard-control w-full px-2 sm:px-3"
              value={tool.name}
              disabled={busy}
              onChange={event => chooseTool(event.currentTarget.value)}
            >
              {catalog.tools.map(({ name }) => <option key={name} value={name}>{name}</option>)}
            </select>
            <p class="text-sm text-slate-300">{tool.description}</p>
          </div>
          {fields.map(field => (
            <Field
              key={field.name}
              field={field}
              value={values[field.name]}
              error={errors[field.name]}
              disabled={busy}
              onChange={value => setValues(previous => ({ ...previous, [field.name]: value }))}
            />
          ))}
          {!project && <p class="text-sm text-slate-300">Select a project to run tools.</p>}
          {confirmArgs ? (
            <div role="alert" class="grid gap-2 rounded-md border border-amber-400/50 p-3 text-sm">
              <p>Index this registered project? Root: <span class="font-mono wrap-anywhere">{project.root}</span></p>
              <p class="text-slate-300">Indexing never registers or changes the repository registry.</p>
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
              class="dashboard-control w-fit px-4 hover:bg-slate-800 disabled:cursor-wait"
              disabled={!project || busy}
            >
              {busy ? 'Running…' : `Run ${tool.name}`}
            </button>
          )}
        </form>
      )}
      {run && <Outcome run={run} replay={replay} canContinue={run.projectId === projectId && !busy} onContinue={() => send(run.tool, replay)} />}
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
      {hint && <p id={hintId} class="text-xs text-slate-400">{hint}</p>}
      {error && <p id={errorId} class="text-xs text-rose-300">{error}</p>}
    </>
  );

  if (field.kind === 'boolean') {
    return (
      <div class="grid gap-1">
        <label class="flex items-center gap-2 text-sm">
          <input {...shared} type="checkbox" checked={value === true} onChange={event => onChange(event.currentTarget.checked)} />
          {name}
        </label>
        {messages}
      </div>
    );
  }

  if (field.kind === 'enum-list') {
    return (
      <fieldset class="grid gap-2" aria-describedby={describedBy} aria-invalid={shared['aria-invalid']} disabled={disabled}>
        <legend class="text-sm font-semibold">{name}</legend>
        {field.options.map(option => (
          <label key={option} class="flex items-center gap-2 text-sm">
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

  const label = <label for={id} class="text-sm font-semibold">{name}</label>;
  if (field.kind === 'enum') {
    return (
      <div class="grid gap-1">
        {label}
        <select {...shared} class="dashboard-control w-full px-2 sm:px-3" value={value} onChange={event => onChange(event.currentTarget.value)}>
          {!field.required && <option value="">Default</option>}
          {field.options.map(option => <option key={option} value={option}>{option}</option>)}
        </select>
        {messages}
      </div>
    );
  }

  const isNumber = field.kind === 'integer';
  return (
    <div class="grid gap-1">
      {label}
      <input
        {...shared}
        class="dashboard-control w-full px-2 sm:px-3"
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

function Outcome({ run, replay, canContinue, onContinue }) {
  if (run.status === 'pending') {
    return <p role="status" class="text-sm text-slate-300">Running {run.tool}…</p>;
  }
  if (run.status === 'transport') {
    const { message, status, code } = run.error;
    return (
      <div role="alert" class="grid gap-1 rounded-md border border-rose-400/50 p-3 text-sm">
        <p class="font-semibold text-rose-300">Request failed{status ? ` (HTTP ${status}${code ? `, ${code}` : ''})` : ''}</p>
        <p>{message}</p>
      </div>
    );
  }

  const { envelope } = run;
  const { error } = envelope;
  return (
    <div class="grid gap-4 border-t border-slate-700 pt-4 text-sm">
      <p>
        <span class="font-semibold">Status:</span> <code class="font-mono">{envelope.status}</code>
        {envelope.read_status && (
          <> · {envelope.read_status.stale ? 'stale' : 'fresh'} · generation <code class="font-mono wrap-anywhere">{envelope.read_status.generation}</code></>
        )}
        {envelope.coverage && <> · coverage {envelope.coverage.complete ? 'complete' : 'partial'}</>}
        {envelope.truncated && <> · truncated ({envelope.truncation_reason ?? 'unknown'})</>}
      </p>
      <p>{envelope.summary}</p>
      {error && (
        <div role="alert" class="grid gap-1 rounded-md border border-rose-400/50 p-3">
          <p class="font-semibold">{error.code}: {error.message}</p>
          {error.hint && <p class="text-slate-300">Hint: {error.hint}</p>}
          {error.retry_after_ms !== undefined && <p class="text-slate-300">Retry after {error.retry_after_ms} ms (not retried automatically).</p>}
        </div>
      )}
      {envelope.next_tools?.length > 0 && <p class="text-slate-300">Next tools: {envelope.next_tools.join(', ')}</p>}
      {envelope.next && (
        <div class="grid gap-2">
          <p>Next cursor: <code class="font-mono wrap-anywhere">{envelope.next}</code></p>
          <p>Original arguments:</p>
          <pre class="overflow-auto rounded-md bg-slate-950 p-3 font-mono text-xs">{payloadText(run.args)}</pre>
          <button type="button" class="dashboard-control w-fit px-3" disabled={!canContinue || !replay} onClick={onContinue}>
            Continue with cursor
          </button>
        </div>
      )}
      <pre class="overflow-auto rounded-md bg-slate-950 p-3 font-mono text-xs">{payloadText(envelope.payload)}</pre>
    </div>
  );
}
