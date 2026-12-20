import { DialogSession, type Inputs } from "./dialog-session";

export function protectedDraft(session: DialogSession, onFailure: (fault: unknown) => void, delay: (action: () => void, ms: number) => () => void = (action, ms) => {
  const timer = setTimeout(action, ms);
  return () => clearTimeout(timer);
}) {
  let inputs = session.saved;
  let position = { anchor: 0, head: 0 };
  let cancelTimer: (() => void) | undefined;
  let flight: Promise<void> | undefined;
  const cancel = () => { cancelTimer?.(); cancelTimer = undefined; };
  function persist() {
    if (!flight) {
      const operation = (async () => {
        let snapshot: Inputs;
        do { snapshot = inputs; await session.save(snapshot); } while (snapshot !== inputs);
      })();
      flight = operation.finally(() => { flight = undefined; });
    }
    return flight;
  }
  return {
    snapshot: () => ({ inputs, position }),
    select(anchor: number, head: number) { position = { anchor, head }; },
    change(next: Inputs) {
      if (session.metadata.readOnly || session.metadata.completed || session.metadata.phase !== "waiting") return;
      inputs = next; cancel();
      cancelTimer = delay(() => { cancelTimer = undefined; void persist().catch(onFailure); }, 250);
    },
    persist,
    async choose(confirmed: boolean) {
      cancel();
      await persist();
      await session.submit(confirmed);
    },
    dispose: cancel
  };
}
