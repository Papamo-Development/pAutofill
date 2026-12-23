// Is the phone still sending texts to pSMS? iOS sometimes turns the Shortcuts automation off
// without saying so, and text message codes then quietly stop arriving. pSMS keeps when each
// phone last sent a text and last checked in; this reads that report and turns it into a
// warning, by the same rules as the pSMS inbox and pSMS for Mac, from most to least certain.
// The report holds times and a count, never a message. The desktop app ports `warning` in
// `desktop/core/src/health.rs`. The warning says what happened; the guide teaches the fix.
const phoneHealth = (() => {
  const guide = "https://www.papamo.dev/docs/sms/phone-health";
  // How long a report is kept before asking again, and how long a closed warning stays away.
  const fresh = 10 * 60 * 1000, pause = 24 * 60 * 60 * 1000;
  const time = Number.isFinite;
  // `report` is the answer of `/otp/health`; `now` is in seconds, like the report's times.
  function warning(report, now) {
    const phones = Array.isArray(report?.phones) ? report.phones : [];
    const texts = phones.map(p => p?.last_message_at).filter(time);
    const newest = texts.length ? Math.max(...texts) : null;
    if (time(report?.missed_at) && (newest === null || newest < report.missed_at))
      return {kind:"missed", title:"Your iPhone stopped sending texts", detail:"A text reached your Mac but not pSMS, so its code can't be filled."};
    const late = phones.map(p => p?.checked_in_at).filter(t => time(t) && now - t > 26 * 3600);
    if (late.length)
      return {kind:"checkin", title:"Your iPhone hasn't checked in for " + Math.floor((now - Math.max(...late)) / 3600) + " hours", detail:"iOS may have turned its automations off, so text message codes won't arrive."};
    if (newest !== null && (report.recent_messages_7d || 0) >= 14 && now - newest > 36 * 3600)
      return {kind:"quiet", title:"No texts from your iPhone in " + Math.floor((now - newest) / 3600) + " hours", detail:"That's unusual for you. If you've had texts since, check the automation."};
    return null;
  }
  // A closed warning comes back after a day, or at once when a different one takes its place.
  const visible = (state, dismissed, now) =>
    state?.warning && !(dismissed?.kind === state.warning.kind && now - dismissed.at < pause) ? state.warning : null;
  const api = globalThis.browser ?? (typeof chrome === "undefined" ? undefined : chrome);
  async function owner(pair) {
    const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("health " + pair.server + " " + pair.token));
    return Array.from(new Uint8Array(bytes), n => n.toString(16).padStart(2, "0")).join("");
  }
  // Reads the report for the connected inbox, at most once in ten minutes, and keeps the
  // warning in session storage for the popup and the toolbar badge. A server older than
  // `/otp/health` answers 404, which shows nothing.
  async function refresh(now = Date.now()) {
    const {pair, phoneHealth: last} = await api.storage.session.get(["pair", "phoneHealth"]);
    if (!pair?.token || !pair.server) {
      if (last) await api.storage.session.remove("phoneHealth");
      return null;
    }
    const who = await owner(pair);
    if (last?.owner === who && now - last.at < fresh) return last;
    let found = last?.owner === who ? last.warning : null;
    try {
      const response = await fetch(pair.server + "/otp/health", {headers:{Authorization:"Bearer " + pair.token},
        credentials:"omit", redirect:"error", cache:"no-store", signal:AbortSignal.timeout(4000)});
      // Offline or a server fault keeps the last answer; anything else replaces it.
      if (response.ok) found = warning(await response.json(), now / 1000);
      else if (response.status < 500) found = null;
    } catch { /* Asked again in ten minutes. */ }
    const state = {owner:who, at:now, warning:found};
    if ((await api.storage.session.get("pair")).pair?.token !== pair.token) return null;
    await api.storage.session.set({phoneHealth:state});
    return state;
  }
  // The warning to show now, or null: none, closed, or while pAutofill is locked.
  async function current(now = Date.now()) {
    const [{phoneHealth: state, pair, locked}, {healthDismissed}] = await Promise.all([
      api.storage.session.get(["phoneHealth", "pair", "locked"]), api.storage.local.get("healthDismissed")]);
    if (!pair?.token || locked === true || state?.owner !== await owner(pair)) return null;
    return visible(state, healthDismissed, now);
  }
  async function dismiss(kind, now = Date.now()) {
    await api.storage.local.set({healthDismissed:{kind, at:now}});
  }
  return {guide, warning, visible, refresh, current, dismiss};
})();
