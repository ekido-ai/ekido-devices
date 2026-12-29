const WORDS = {
  not_installed: "Not set up yet",
  installing: "Setting up",
  ready: "Ready",
  working: "Working",
  paused: "Paused",
};

window.__TAURI__.core.invoke("state").then((state) => {
  document.getElementById("state").textContent = WORDS[state];
});
