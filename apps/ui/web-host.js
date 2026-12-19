let generation = 0;
let revoke;

export function createHost() {
  return { call(name, request) {
    if (name !== "extension") throw new Error("Denied");
    revoke?.();
    if (request === "close") return;
    const id = ++generation;
    const frame = document.createElement("iframe");
    frame.sandbox = "allow-scripts";
    frame.credentialless = true;
    frame.hidden = true;
    frame.referrerPolicy = "no-referrer";
    const nonce = Array.from(crypto.getRandomValues(new Uint32Array(4))).join("");
    frame.srcdoc = `<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-${nonce}'; worker-src blob:; connect-src 'none'; base-uri 'none'; form-action 'none'">
<script nonce="${nonce}">
addEventListener("message", event => {
  if (event.source !== parent || event.data !== "${nonce}" || event.ports.length !== 1) return;
  const port = event.ports[0];
  port.onmessage = start => {
    port.onmessage = null;
    const { code, generation } = start.data;
    const url = URL.createObjectURL(new Blob([code], {type:"text/javascript"}));
    const worker = new Worker(url);
    URL.revokeObjectURL(url);
    let used = false;
    function finish(result) {
      worker.terminate();
      port.postMessage({ generation, result });
      port.close();
    }
    worker.onmessage = reply => {
      const value = reply.data;
      if (value === "summary") {
        worker.postMessage(used ? null : start.data.summary);
        used = true;
      }
      else if (typeof value === "string" && value.length <= 256) finish(value);
      else finish("请求已拒绝");
    };
    worker.onerror = () => finish("插件异常");
    setTimeout(() => finish("插件超时"), 380);
  };
}, {once:true});
parent.postMessage("${nonce}", "*");
</script>`;
    return new Promise(resolve => {
      const channel = new MessageChannel();
      function finish(value) {
        clearTimeout(timer);
        window.removeEventListener("message", handshake);
        channel.port1.close();
        frame.remove();
        if (id === generation) revoke = undefined;
        resolve(value);
      }
      function handshake(event) {
        if (event.source !== frame.contentWindow || event.origin !== "null" || event.data !== nonce) return;
        window.removeEventListener("message", handshake);
        frame.contentWindow.postMessage(nonce, "*", [channel.port2]);
        channel.port1.onmessage = event => {
          if (id === generation && event.data.generation === id && typeof event.data.result === "string") finish(event.data.result);
        };
        channel.port1.postMessage({generation:id, code:request.code, summary:request.summary});
      }
      const timer = setTimeout(() => finish("插件超时"), 1100);
      revoke = () => finish("租约已结束");
      window.addEventListener("message", handshake);
      document.body.append(frame);
    });
  }};
}
