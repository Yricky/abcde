export class Child extends Parent {
    get value() {return super.value;}
    set value(input) {super.value = input;}
    read(x){return super.read(x);}
    later() { return () => super.value; }
    async again(x) {return await super.read(x);}
    static read(x) {return super.read(x);}
}
