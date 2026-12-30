// The GPU shader cache can still be cold after a quick restart. Paint the
// real home page with theme colors before compositing decorative layers.
(() => {
  if (window !== window.top || !['/', '/index.html'].includes(location.pathname) ||
      !window.PerformanceObserver?.supportedEntryTypes?.includes('paint')) return;
  document.addEventListener('readystatechange', () => {
    if (performance.getEntriesByType('navigation')[0]?.type !== 'navigate') return;
    const root = document.documentElement;
    const finish = () => {
      observer.disconnect();
      clearTimeout(timeout);
      delete root.dataset.nfFirstPaint;
    };
    const observer = new PerformanceObserver(entries => {
      if (entries.getEntriesByName('first-contentful-paint').length) finish();
    });
    observer.observe({type: 'paint', buffered: true});
    // A hidden or minimized window might not receive paint timing entries.
    const timeout = setTimeout(finish, 1500);
    root.dataset.nfFirstPaint = '';
  }, {once: true});
})();
