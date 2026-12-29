import type { WorkerIncoming, WorkerOutgoing } from "./protocol";
import { createWorkerRuntime } from "./worker-core";

const scope = self as unknown as {
  postMessage: (message: WorkerOutgoing, transfer?: unknown[]) => void;
  onmessage: ((event: MessageEvent<WorkerIncoming>) => void) | null;
};

const handle = createWorkerRuntime((message, transfer) => {
  if (transfer && transfer.length > 0) scope.postMessage(message, transfer);
  else scope.postMessage(message);
});

scope.onmessage = (event) => {
  void handle(event.data);
};
