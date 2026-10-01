// JSON with exact 64-bit integers. Tessarq amounts are u64 base units (1 TSRQ = 10^9), so a
// balance above about 9 million TSRQ doesn't fit a JavaScript number. Integers that don't fit
// parse as BigInt; BigInts serialise as plain digits.

// A Unicode noncharacter: legal inside JSON strings, and never in data from the chain.
const MARK = "﷐";

// Quote every integer literal of 16+ digits outside strings, so the reviver can see its digits
// (for engines without the reviver's `context.source`).
function quoteBigIntegers(text) {
  let out = "";
  let i = 0;
  let inString = false;
  while (i < text.length) {
    const c = text[i];
    if (inString) {
      out += c;
      if (c === "\\") {
        out += text[i + 1] ?? "";
        i += 2;
        continue;
      }
      if (c === '"') inString = false;
      i++;
      continue;
    }
    if (c === '"') {
      inString = true;
      out += c;
      i++;
      continue;
    }
    if ((c >= "0" && c <= "9") || (c === "-" && text[i + 1] >= "0" && text[i + 1] <= "9")) {
      let j = i + 1;
      while (j < text.length && /[0-9.eE+-]/.test(text[j])) j++;
      const lit = text.slice(i, j);
      out += /^-?\d{16,}$/.test(lit) ? `"${MARK}${lit}"` : lit;
      i = j;
      continue;
    }
    out += c;
    i++;
  }
  return out;
}

export function parseJson(text) {
  return JSON.parse(quoteBigIntegers(text), (_key, value) => {
    if (typeof value === "string" && value.startsWith(MARK)) {
      const big = BigInt(value.slice(MARK.length));
      return big >= BigInt(Number.MIN_SAFE_INTEGER) && big <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(big) : big;
    }
    return value;
  });
}

export function stringifyJson(value, indent) {
  const text = JSON.stringify(value, (_key, v) => (typeof v === "bigint" ? `${MARK}${v}` : v), indent);
  return text.replace(/"﷐(-?\d+)"/g, "$1");
}
