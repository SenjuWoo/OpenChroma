# Source map

- core/ holds portable scene data, sampling, effect math and atomic settings.
- engine/ owns hardware, capture, diagnostics and scheduling.
- agent/ owns the tray icon, automation, shortcuts and key capture.
- studio/ owns the detachable native desktop editor and the opt-in community client.
- scripts/ owns checks, measurements and packaging.
- docs/ contains protocol notes and the initial design study.
- target/, private/ and dist/ are local outputs. Never package live settings, diagnostics, USB paths or vendor material.
