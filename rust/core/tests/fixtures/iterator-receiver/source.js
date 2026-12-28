export function visit(items) {
  try {
    for (const item of items) {
      this.visit(item);
    }
  } catch (error) {
    this.failed(error);
  }
}

export async function load(items) {
  try {
    for (const item of items) {
      await this.visit(item);
    }
  } catch (error) {
    this.failed(error);
  }
}

export function siblings(first, second, visit) {
  try {
    for (const item of first) visit(item);
    visit(0);
    for (const value of second) visit(value);
  } catch (error) {
    return visit(error);
  }
}
