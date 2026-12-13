import { createObservation } from "/observation.mjs";

const { ports } = await (await fetch("/ports")).json();
const observer = createObservation({ ports });
for (const port of Object.keys(ports)) {
  observer.mountFeedback(document.getElementById(port), port);
}

const consent = document.getElementById("signal-consent");
consent.checked = false;
consent.addEventListener("change", () => observer.setInteractionConsent(consent.checked));
document.getElementById("signal-press").addEventListener("click", () => observer.press("save"));
document.getElementById("signal-blocked").addEventListener("click", () => observer.blocked("save"));
