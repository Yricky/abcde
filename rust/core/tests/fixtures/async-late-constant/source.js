export async function guarded(service, input) {
  service.log('start');
  const value = input.value;
  if (value === undefined || value.length === 0) { service.failed(); return; }
  const prepared = service.prepare(value);
  if (!prepared || prepared.length === 0) { service.failed(); return; }
  try {
    const first = await service.decode(prepared);
    const second = await service.finish(first);
    service.done(second);
    return second;
  } catch (error) {
    service.error(error);
    service.failed();
    return value;
  }
}
