import { parentPort } from "node:worker_threads";
import type { WorkerIncoming, WorkerOutgoing } from "./protocol";
import { createWorkerRuntime } from "./worker-core";

const port = parentPort!;
const handle = createWorkerRuntime((message, transfer) => {
  if (transfer && transfer.length > 0)
    port.postMessage(message, transfer as never[]);
  else port.postMessage(message);
});

port.on("message", (message: WorkerIncoming) => {
  void handle(message);
});
