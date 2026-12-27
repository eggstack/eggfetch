// Experimental prototype entry point (see docs/architecture/ffi-and-node.md);
// API may change without notice. Expects the napi build artifact at
// `./eggfetch.node`; Tier 1 skips the JS surface when it is absent.
const { EggfetchClient, EggfetchResponse } = require('./eggfetch.node');

module.exports = {
  EggfetchClient,
  EggfetchResponse,
  default: { EggfetchClient, EggfetchResponse },
};
