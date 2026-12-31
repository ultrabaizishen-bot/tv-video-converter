// wry IPC 适配层：把 window.pywebview.api.* 映射到 window.ipc.postMessage
(function () {
  let seq = 1;
  const pending = new Map();

  window.__rpc = {
    resolve(id, data) {
      const entry = pending.get(id);
      if (entry) {
        pending.delete(id);
        entry(data);
      }
    },
  };

  function call(method, args) {
    return new Promise((resolve, reject) => {
      const id = seq++;
      pending.set(id, resolve);
      try {
        window.ipc.postMessage(JSON.stringify({ id, method, args }));
      } catch (err) {
        pending.delete(id);
        reject(err);
        return;
      }
      const timeoutMs = method === "recommend_parallel" ? 240000
        : method === "analyze" ? 180000
        : method === "get_state" ? 15000
        : 60000;
      setTimeout(() => {
        if (pending.has(id)) {
          pending.delete(id);
          reject(new Error("调用超时：" + method));
        }
      }, timeoutMs);
    });
  }

  window.pywebview = {
    api: new Proxy({}, { get: (_target, method) => (...a) => call(String(method), a) }),
  };

  document.addEventListener("DOMContentLoaded", () => {
    window.dispatchEvent(new Event("pywebviewready"));
  });
})();
