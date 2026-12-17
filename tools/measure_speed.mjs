// Times of crates/telchar-render/examples/speed.rs as WebAssembly, in the
// engine of Chromium browsers:
//
//   CARGO_TARGET_DIR=target/wasm cargo build --release -p telchar-render \
//     --example speed --target wasm32-unknown-unknown
//   node tools/measure_speed.mjs \
//     target/wasm/wasm32-unknown-unknown/release/examples/speed.wasm
import fs from "node:fs";

const module = await WebAssembly.compile(fs.readFileSync(process.argv[2]));
const { exports } = await WebAssembly.instantiate(module, {});
const step = () => {
  const start = performance.now();
  if (exports.main(0, 0) !== 0) throw new Error("the step failed");
  return performance.now() - start;
};
const times = [];
for (let round = 0; round < 40; round++) {
  const made = step();
  const drawn = step();
  if (round < 5) console.log(`picture ${round}: page made in ${made.toFixed(1)} ms, drawn in ${drawn.toFixed(1)} ms`);
  if (round > 0) times.push(drawn);
}
times.sort((a, b) => a - b);
console.log(`after a change: median ${times[times.length >> 1].toFixed(1)} ms, longest ${times.at(-1).toFixed(1)} ms`);
