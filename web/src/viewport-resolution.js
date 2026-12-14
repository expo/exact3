function watchViewportResolution(changed) {
    let query;
    const read = () => window.devicePixelRatio;
    function close() {
        query?.removeEventListener('change', update);
        query = undefined;
    }
    function refresh() {
        close();
        query = matchMedia('(resolution: ' + read() + 'dppx)');
        query.addEventListener('change', update);
    }
    function update(event) {
        if (event.currentTarget !== query) return;
        refresh();
        changed();
    }
    refresh();
    return {read, refresh, close};
}
