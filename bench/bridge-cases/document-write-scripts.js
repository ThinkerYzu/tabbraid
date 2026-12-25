// (document-write-scripts.html) tells the page which of its written scripts ran
(parent.ran || ran)(window, new URL(document.currentScript.src).search.slice(1));
