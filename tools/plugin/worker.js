export const Text = "text";
export const View = "view";
export function mount(root) {
  root();
}
export const host = {
  async call(name, operation) {
    if (name !== "reading" || operation !== "summary") throw Error("Denied");
    return new Promise((resolve, reject) => {
      addEventListener("message", event => event.data === null ? reject(Error("Expired")) : resolve(event.data), {once:true});
      postMessage("summary");
    });
  },
  post(name, result) {
    if (name === "result") postMessage(String(result));
  }
};
