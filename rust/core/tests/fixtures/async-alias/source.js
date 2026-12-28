export async function run(service, input) {
  if (service.test(input)) return 1;
  await service.read(input);
  try {
    await service.second(input);
  } catch (error) {
    service.failure(error);
  }
  return await service.end(input);
}
