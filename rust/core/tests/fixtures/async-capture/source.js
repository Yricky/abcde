export async function capture(input, step) {
  let value = input;
  const read = () => value;
  value = await step(read);
  return read;
}

export async function snapshot(input, step) {
  const read = () => [this, input];
  await step(read);
  return read;
}
