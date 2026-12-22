/* ICN Rehearsal Node — landing page behavior.
 *
 * Read-only: this page NEVER handles a credential. It calls two unauthenticated,
 * non-secret endpoints on its own origin:
 *   GET /v1/health           — gateway health (the restricted proxy forwards it)
 *   GET /build-info.json     — build provenance staged into the image
 * Sessions are minted only by the operator inside the VM
 * (`sudo icn-demo-session-link`); no browser request can mint one.
 */
(function () {
  "use strict";

  function byId(id) { return document.getElementById(id); }

  function fetchJson(url, timeoutMs) {
    var ctl = new AbortController();
    var timer = setTimeout(function () { ctl.abort(); }, timeoutMs || 6000);
    return fetch(url, { signal: ctl.signal, cache: "no-store" })
      .then(function (resp) {
        if (!resp.ok) { throw new Error("HTTP " + resp.status); }
        return resp.json();
      })
      .finally(function () { clearTimeout(timer); });
  }

  function setChip(cls, text) {
    var chip = byId("health-chip");
    chip.className = "chip " + cls;
    chip.textContent = text;
  }

  function loadStatus() {
    setChip("neutral", "⏳ Checking services…");
    byId("status-error").hidden = true;
    byId("status-retry").hidden = true;
    fetchJson("/v1/health", 20000).then(function (status) {
      byId("diag-status").textContent = JSON.stringify(status, null, 2);
      if (status.status === "ok") {
        setChip("ok", "✓ Services available");
        byId("workspace-line").textContent =
          "Workspace counts are an operator view: sudo icn-demo-status on the VM.";
      } else {
        setChip("warn", "✗ Gateway unavailable");
        byId("workspace-line").textContent = "";
        showError("The rehearsal gateway is not answering. If the appliance " +
          "just started, give it a minute and check again.");
      }
    }).catch(function (err) {
      setChip("warn", "✗ Services unavailable");
      byId("workspace-line").textContent = "";
      byId("diag-status").textContent = "status request failed: " + err.message;
      showError("This page could not reach the rehearsal services (" +
        err.message + "). If the appliance just started, give it a minute " +
        "and check again. Otherwise see Diagnostics below.");
    });
  }

  function showError(msg) {
    var e = byId("status-error");
    e.textContent = msg;
    e.hidden = false;
    byId("status-retry").hidden = false;
  }

  function loadBuildInfo() {
    fetchJson("/build-info.json", 6000).then(function (info) {
      byId("diag-build").textContent = JSON.stringify(info, null, 2);
      var commit = info.git_commit ? String(info.git_commit).slice(0, 8) : "unknown";
      var when = info.build_timestamp || "unknown time";
      byId("build-line").textContent =
        "Build: commit " + commit + " · built " + when +
        (info.demo_profile ? " · demo profile" : "");
    }).catch(function (err) {
      byId("diag-build").textContent = "build-info request failed: " + err.message;
      byId("build-line").textContent = "Build: provenance file not available on this origin.";
    });
  }

  byId("status-retry").addEventListener("click", loadStatus);
  loadStatus();
  loadBuildInfo();
})();
