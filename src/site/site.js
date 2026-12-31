// Enhance native tables without a dependency on a running publisher.
document.addEventListener("DOMContentLoaded", () => {
  for (const table of document.querySelectorAll("table[data-fhir=generated]")) {
    if (!table.tBodies.length || table.tBodies[0].rows.length < 12) continue;
    const filter = document.createElement("input");
    filter.type = "search";
    filter.placeholder = "Filter rows";
    filter.setAttribute("aria-label", "Filter " + (table.tHead?.innerText || "table"));
    filter.addEventListener("input", () => {
      const query = filter.value.trim().toLowerCase();
      for (const row of table.tBodies[0].rows) row.hidden = !row.textContent.toLowerCase().includes(query);
    });
    table.before(filter);
  }
  const target = location.hash.slice(1);
  if (target) {
    const anchor = document.getElementsByName(decodeURIComponent(target))[0];
    const panel = anchor?.closest("#tabs > div");
    if (panel && window.jQuery && jQuery.fn.tabs) {
      const tabs = Array.from(panel.parentElement.children).filter(el => el.tagName === "DIV");
      jQuery("#tabs").tabs("option", "active", tabs.indexOf(panel));
      anchor.scrollIntoView();
    }
  }
});
