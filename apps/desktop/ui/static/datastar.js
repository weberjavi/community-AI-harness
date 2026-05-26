// Local UI enhancement entry point.
//
// Phase 1 keeps pages server-rendered and local-first. This file is served
// from 127.0.0.1 rather than a CDN so the desktop app has no external UI
// runtime dependency. Replace this placeholder with the official vendored
// Datastar bundle before using Datastar-specific attributes in production UI.

window.CommunityAIHarness = window.CommunityAIHarness || {};
window.CommunityAIHarness.uiRuntime = "local-phase-1";
