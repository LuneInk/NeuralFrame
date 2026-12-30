'use strict';

// One verified release for the shader, both client architectures and helper.
// Never mix host protocol versions: 1.17.0 speaks IPC v11, and a 1.16.x or
// 1.17.0-beta.1 half refuses to talk to it. Both halves ship from this pin, so
// a payload built from here is always a matched pair. Digest supplied by
// GitHub's release API.
// The desktop embeds the same digest list for installation verification.
// The overlay also uses addon64Size and its digest before enabling sliders.
// Include both loader layer architectures for Vulkan interop.
module.exports = require('./feeder-release.json');
