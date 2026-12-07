// StreamSalvage first-party funnel counter. Reports three things to /api/track
// (a visit, a download click, a Buy click),
// which keeps daily totals only: no cookies, no visitor id, nothing personal.
(function () {
  if (navigator.webdriver) return;

  var path = location.pathname.replace(/\/+$/, '') || '/';

  function send(event, extra) {
    var payload = { event: event, path: path };
    for (var key in extra || {}) payload[key] = extra[key];
    var body = JSON.stringify(payload);
    try {
      var blob = new Blob([body], { type: 'application/json' });
      if (navigator.sendBeacon && navigator.sendBeacon('/api/track', blob)) return;
    } catch (e) {}
    try {
      fetch('/api/track', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: body,
        keepalive: true,
      });
    } catch (e) {}
  }

  // A "visit" is the first page of a browser-tab session. sessionStorage holds
  // a bare flag, cleared when the tab closes.
  var isNewVisit = false;
  try {
    if (!sessionStorage.getItem('ss_visit')) {
      sessionStorage.setItem('ss_visit', '1');
      isNewVisit = true;
    }
  } catch (e) {}

  if (isNewVisit) {
    var referrer = 'direct';
    try {
      if (document.referrer) {
        var host = new URL(document.referrer).host.toLowerCase();
        referrer = host === location.host ? '' : host;
      }
    } catch (e) {}
    var params = new URLSearchParams(location.search);
    var source = (params.get('utm_source') || params.get('ref') || '').toLowerCase();
    send('visit', { referrer: referrer, source: source });
  }

  document.addEventListener(
    'click',
    function (e) {
      var el = e.target && e.target.closest ? e.target.closest('a, button') : null;
      if (!el) return;
      var href = el.getAttribute('href') || '';
      var onclick = el.getAttribute('onclick') || '';
      if (/\/releases\/download\/|\.exe($|\?)/.test(href)) send('download_click');
      else if (onclick.indexOf('handleBuyClick') !== -1) send('buy_click');
    },
    true,
  );
})();
