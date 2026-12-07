/// <reference lib="webworker" />
// Module worker around `computeLayout`: the dashboard hands it a filtered subgraph and gets the
// positions back as one transferable buffer. No DOM, no imports beyond the layout itself, so the
// worker bundle stays small and the math stays testable in Node.

import { computeLayout } from './layout.ts';

interface LayoutRequest {
  requestId: number;
  viewport: { width: number; height: number };
  // `path` is the node's graph-relative file: the layout boosts springs whose endpoints share a file
  // or a parent directory, so a module's symbols stay one island.
  nodes: { id: string; path?: string | null; file?: string | null; x?: number | null; y?: number | null }[];
  edges: { source: string; target: string; kind: string; weight: number }[];
}

const worker = self as unknown as DedicatedWorkerGlobalScope;

worker.onmessage = ({ data }: MessageEvent<LayoutRequest>) => {
  const { requestId, nodes, edges, viewport } = data;
  try {
    const { positions, bounds, warm_started, iterations } = computeLayout(nodes, edges, { viewport });
    worker.postMessage({ requestId, positions, bounds, warm_started, iterations }, [positions.buffer]);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    worker.postMessage({ requestId, error: message });
  }
};
