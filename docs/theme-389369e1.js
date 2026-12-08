// The reader's theme in the offline site: System, Light or Dark, kept in the browser under the key the website uses too
// (website/src/site.js, which does this there). It runs in the head, before the page is drawn, so a page never flashes in the other theme.
(function () {
  "use strict";
  var KEY = "fortis-theme";
  var page = document.documentElement;

  function kept() {
    try { return localStorage.getItem(KEY); } catch (e) { return null; }   // storage may be off
  }

  function apply(value) {
    if (value === "light" || value === "dark") page.setAttribute("data-theme", value);
    else page.removeAttribute("data-theme");
  }

  page.classList.add("js");
  apply(kept());
  document.addEventListener("DOMContentLoaded", function () {
    var menu = document.getElementById("theme");
    if (!menu) return;
    menu.value = page.getAttribute("data-theme") || "system";
    menu.addEventListener("change", function () {
      apply(menu.value);
      try { localStorage.setItem(KEY, menu.value); } catch (e) { /* it holds for this page */ }
    });
    // another tab of the site chose one
    window.addEventListener("storage", function (e) {
      if (e.key !== KEY) return;
      apply(e.newValue);
      menu.value = page.getAttribute("data-theme") || "system";
    });
  });
})();
