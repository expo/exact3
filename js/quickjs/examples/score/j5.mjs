import { gen, promise, runPromise, withScheduler } from "effect/Effect";
import { make } from "effect/Scheduler";
const scheduler = make(task => queueMicrotask(task));
export function main() {
    return runPromise(withScheduler(gen(function* () {
        let sum = 0;
        for (let i = 0; i < 10000; i++)
            sum = yield* promise(() => Promise.resolve(sum + i));
        return sum;
    }), scheduler));
}
