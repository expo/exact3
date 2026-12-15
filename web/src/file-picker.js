let pickerHost;
function fileChange(handler) {
  return function (event) {
    event.stopPropagation();
    const input = event.target, files = input.files, key = input._k ?? input.dataset.k;
    const deliver = app => {
      if (!input.isConnected || !r.contains(input) || (input._k ?? input.dataset.k) !== key) return;
      const picked = app.pickFiles(files);
      return handler.call(this, {target: input, picked, stopPropagation() {}});
    };
    if (pickerHost) return deliver(pickerHost);
    return $modReady.then(host => host.dataSources()).then(app => {
      pickerHost = app;
      return deliver(app);
    });
  };
}
