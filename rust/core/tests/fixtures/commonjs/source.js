const helper = require("helper");
exports.initial = this;
exports.argumentsMatch = arguments[0] === exports && arguments.length === 5;
exports.loader = function (value) {
    return [value, this, helper, exports, module, __filename, __dirname];
};
if (helper.stop) return;
module.exports = { result: helper.value, original: exports };
