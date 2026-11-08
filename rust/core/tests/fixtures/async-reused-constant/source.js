export async function reused(service, input) {
  try {
    const helper = new service.Helper();
    const first = await service.prepare(input);
    await service.init(first);
    const last = await service.finish(first);
    return helper.encode(last.data);
  } catch (error) {
    service.log(error);
    return input;
  }
}
