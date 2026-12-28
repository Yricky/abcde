export function create(factory, Maker, flag, input) {
  return [
    factory.read(input),
    new Maker(input),
    flag ? factory.left() : factory.right(),
    { value: factory.wrap(input) },
    input + 1,
    factory.many(1, 2, 3, input)
  ];
}

export function createProtected(factory, value) {
  try {
    return [factory.read(value), factory.wrap(value)];
  } catch (error) {
    return error;
  }
}
