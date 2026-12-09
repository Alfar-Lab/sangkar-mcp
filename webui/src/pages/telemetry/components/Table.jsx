export default function Table({ caption, headers, rows, empty = 'No rows in this window.' }) {
  return (
    <div class="min-w-0 overflow-x-auto">
      <table class="w-full min-w-max border-collapse text-left text-xs">
        {caption && <caption class="mb-2 text-left text-xs font-semibold text-muted">{caption}</caption>}
        <thead>
          <tr class="border-b border-border text-muted">
            {headers.map(header => <th scope="col" class="px-2 py-1 font-medium">{header}</th>)}
          </tr>
        </thead>
        <tbody>
          {rows.length ? rows.map(cells => (
            <tr class="border-b border-border align-top">
              {cells.map(cell => <td class="px-2 py-1 font-mono">{cell}</td>)}
            </tr>
          )) : (
            <tr><td colSpan={headers.length} class="px-2 py-2 text-muted">{empty}</td></tr>
          )}
        </tbody>
      </table>
    </div>
  );
}
