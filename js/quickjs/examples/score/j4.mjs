import { array, number, object, string } from "zod";
const stop = object({station: string(), minute: number()});
const route = object({id: number(), stops: array(stop)});
const rows = Array.from({length: 10000}, (_, i) => ({
    id: i, stops: [{station: "Central", minute: i % 16 === 0 ? "late" : i % 60}]
}));
export function main() {
    let valid = 0;
    for (const row of rows) {
        const result = route.safeParse(row);
        if (result.success && result.data.stops[0].minute === row.stops[0].minute) valid++;
        else if (result.error.issues[0].path.join(".") !== "stops.0.minute")
            throw new Error("wrong validation issue");
    }
    return valid;
}
