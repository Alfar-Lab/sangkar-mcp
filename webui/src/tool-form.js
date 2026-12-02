// Pure form model for WebUI tool descriptors: schema to fields, defaults, argument building and
// cursor replay. No DOM and no network. `repo` is never a form field (the URL selects the project),
// and `register` is never offered (the WebUI never registers a repository).

export const EXCLUDED_FIELDS = Object.freeze(['repo', 'register']);
const EXCLUDED = new Set(EXCLUDED_FIELDS);
const WHOLE_NUMBER = /^-?\d+$/;

export function fieldsFromSchema(schema) {
  const properties = schema?.properties ?? {};
  const required = new Set(Array.isArray(schema?.required) ? schema.required : []);
  return Object.entries(properties)
    .filter(([name]) => !EXCLUDED.has(name))
    .map(([name, property]) => describeField(name, property ?? {}, required.has(name)));
}

function describeField(name, property, required) {
  const field = {
    name,
    required,
    description: typeof property.description === 'string' ? property.description : '',
    default: property.default,
    min: property.minimum,
    max: property.maximum,
  };
  if (property.type === 'array') {
    const items = property.items ?? {};
    if (Array.isArray(items.enum)) return { ...field, kind: 'enum-list', options: items.enum };
    return { ...field, kind: items.type === 'integer' ? 'integer-list' : 'string-list' };
  }
  if (Array.isArray(property.enum)) return { ...field, kind: 'enum', options: property.enum };
  if (property.type === 'integer') return { ...field, kind: 'integer' };
  if (property.type === 'boolean') return { ...field, kind: 'boolean' };
  return { ...field, kind: 'string' };
}

// Raw UI state per field: text for text-like kinds, boolean, enum string, or string[] for enum-list.
export function initialValues(fields) {
  return Object.fromEntries(fields.map(field => [field.name, initialValue(field)]));
}

function initialValue(field) {
  const { default: value } = field;
  switch (field.kind) {
    case 'boolean':
      return value === true;
    case 'enum-list':
      return Array.isArray(value) ? [...value] : [];
    case 'integer-list':
    case 'string-list':
      return Array.isArray(value) ? value.join(', ') : '';
    default:
      return value === undefined || value === null ? '' : String(value);
  }
}

// Returns { args } with only the fields to send, or { errors } keyed by field name.
// Empty optional fields are omitted so the server applies its own defaults.
export function buildArguments(fields, values) {
  const args = {};
  const errors = {};
  for (const field of fields) {
    if (EXCLUDED.has(field.name)) continue;
    const parsed = parseValue(field, values[field.name]);
    if (parsed.error) errors[field.name] = parsed.error;
    else if (parsed.value !== undefined) args[field.name] = parsed.value;
  }
  return Object.keys(errors).length ? { errors } : { args };
}

function parseValue(field, raw) {
  switch (field.kind) {
    case 'boolean':
      return { value: raw === true };
    case 'integer':
      return parseInteger(field, String(raw ?? '').trim());
    case 'integer-list': {
      const parts = splitList(raw);
      if (!parts.length) return absent(field);
      if (!parts.every(part => WHOLE_NUMBER.test(part))) return { error: 'Enter whole numbers separated by commas.' };
      return { value: parts.map(Number) };
    }
    case 'string-list': {
      const parts = splitList(raw);
      return parts.length ? { value: parts } : absent(field);
    }
    case 'enum': {
      if (raw === '' || raw === undefined || raw === null) return absent(field);
      return field.options.includes(raw) ? { value: raw } : { error: 'Choose a listed value.' };
    }
    case 'enum-list': {
      const picked = Array.isArray(raw) ? raw : [];
      if (!picked.length) return absent(field);
      return picked.every(item => field.options.includes(item)) ? { value: picked } : { error: 'Choose listed values.' };
    }
    default: {
      const text = String(raw ?? '').trim();
      return text ? { value: text } : absent(field);
    }
  }
}

function parseInteger(field, text) {
  if (!text) return absent(field);
  if (!WHOLE_NUMBER.test(text)) return { error: 'Enter a whole number.' };
  const value = Number(text);
  if (!Number.isSafeInteger(value)) return { error: 'Number is too large.' };
  if (field.min !== undefined && value < field.min) return { error: `Must be at least ${field.min}.` };
  if (field.max !== undefined && value > field.max) return { error: `Must be at most ${field.max}.` };
  return { value };
}

function splitList(raw) {
  return String(raw ?? '').split(',').map(part => part.trim()).filter(Boolean);
}

function absent(field) {
  return field.required ? { error: 'Required.' } : {};
}

// Continue a paged result: the original arguments with the new cursor. Null when there is no cursor.
export function replayArguments(args, next) {
  if (typeof next !== 'string' || !next) return null;
  const replay = structuredClone(args);
  for (const name of EXCLUDED_FIELDS) delete replay[name];
  replay.cursor = next;
  return replay;
}

export function isEnvelope(value) {
  return value !== null && typeof value === 'object' &&
    typeof value.status === 'string' && typeof value.summary === 'string';
}

// JSON fallback for any payload shape.
export function payloadText(payload) {
  return JSON.stringify(payload ?? null, null, 2);
}
