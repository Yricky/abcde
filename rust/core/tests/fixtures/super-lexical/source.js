export class Local extends LexicalBase {
    read(cb) {
        const result = super.read();
        cb(() => this.value);
        return result;
    }
    later(key) {
        return () => super.read(key);
    }
    nested() {
        return (x) => () => super.read(x);
    }
    setValue(value) {
        super.value = value;
        return () => this.value;
    }
    static inherited() {
        return () => super.read(42);
    }
}
