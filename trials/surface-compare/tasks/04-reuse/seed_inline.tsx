// The task's behaviour with nothing reused: each stepper written out in
// place and the summary card inline. Every hidden behaviour check passes;
// the structural check refuses it.
function App() {
  const adults = state(2);
  const children = state(0);
  const rooms = state(1);
  const adultsOpen = state(false);
  const childrenOpen = state(false);
  const roomsOpen = state(false);

  function setAdults(n: number) {
    adults = n;
  }
  function setChildren(n: number) {
    children = n;
  }
  function setRooms(n: number) {
    rooms = n;
  }
  function toggle(id: string) {
    adultsOpen = id === "adults" ? !adultsOpen : adultsOpen;
    childrenOpen = id === "children" ? !childrenOpen : childrenOpen;
    roomsOpen = id === "rooms" ? !roomsOpen : roomsOpen;
  }

  return (
    <column gap={8} padding={16}>
      <column gap={4}>
        <row gap={8}>
          <text>Adults</text>
          <button onPress={() => setAdults(adults > 1 ? adults - 1 : 1)} testId="adults-less">−</button>
          <text testId="adults-value">{`${adults}`}</text>
          <button onPress={() => setAdults(adults + 1)} testId="adults-more">+</button>
          <button onPress={() => toggle("adults")} aria-label="About Adults" testId="adults-help">?</button>
        </row>
        {adultsOpen && <text testId="adults-hint">Tap + or − to change it.</text>}
      </column>
      <column gap={4}>
        <row gap={8}>
          <text>Children</text>
          <button onPress={() => setChildren(children > 0 ? children - 1 : 0)} testId="children-less">−</button>
          <text testId="children-value">{`${children}`}</text>
          <button onPress={() => setChildren(children + 1)} testId="children-more">+</button>
          <button onPress={() => toggle("children")} aria-label="About Children" testId="children-help">?</button>
        </row>
        {childrenOpen && <text testId="children-hint">Tap + or − to change it.</text>}
      </column>
      <column gap={4}>
        <row gap={8}>
          <text>Rooms</text>
          <button onPress={() => setRooms(rooms > 1 ? rooms - 1 : 1)} testId="rooms-less">−</button>
          <text testId="rooms-value">{`${rooms}`}</text>
          <button onPress={() => setRooms(rooms + 1)} testId="rooms-more">+</button>
          <button onPress={() => toggle("rooms")} aria-label="About Rooms" testId="rooms-help">?</button>
        </row>
        {roomsOpen && <text testId="rooms-hint">Tap + or − to change it.</text>}
      </column>
      <column padding={8} gap={4}>
        <text testId="card-title">Summary</text>
        <text testId="summary">{`${adults + children} guests in ${rooms} room${rooms === 1 ? "" : "s"}`}</text>
      </column>
    </column>
  );
}
