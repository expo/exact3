function App() {
  const adults = state(2);
  const children = state(0);
  const rooms = state(1);

  function setAdults(n: number) {
    adults = n;
  }
  function setChildren(n: number) {
    children = n;
  }
  function setRooms(n: number) {
    rooms = n;
  }

  return (
    <column gap={8} padding={16}>
      <Stepper label="Adults" id="adults" value={adults} min={1} change={setAdults} />
      <Stepper label="Children" id="children" value={children} min={0} change={setChildren} />
      <Stepper label="Rooms" id="rooms" value={rooms} min={1} change={setRooms} />
      <Card title="Summary">
        <text testId="summary">{`${adults + children} guests in ${rooms} room${rooms === 1 ? "" : "s"}`}</text>
      </Card>
    </column>
  );
}

function Stepper({ label, id, value, min, change }: { label: string; id: string; value: number; min: number; change: (n: number) => void }) {
  const open = state(false);

  function toggle() {
    open = !open;
  }

  return (
    <column gap={4}>
      <row gap={8}>
        <text>{label}</text>
        <button onPress={() => change(value > min ? value - 1 : min)} testId={`${id}-less`}>−</button>
        <text testId={`${id}-value`}>{`${value}`}</text>
        <button onPress={() => change(value + 1)} testId={`${id}-more`}>+</button>
        <button onPress={toggle} aria-label={`About ${label}`} testId={`${id}-help`}>?</button>
      </row>
      {open && <text testId={`${id}-hint`}>Tap + or − to change it.</text>}
    </column>
  );
}

function Card({ title, children }: { title: string; children: JSX }) {
  return (
    <column padding={8} gap={4}>
      <text testId="card-title">{title}</text>
      {children}
    </column>
  );
}
