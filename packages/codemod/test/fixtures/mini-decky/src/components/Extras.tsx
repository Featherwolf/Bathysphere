// SPDX-License-Identifier: MIT
import { DialogButton, Focusable, Field, ProgressBarWithInfo, Spinner, SidebarNavigation, Tabs } from "@decky/ui";
import React, { createContext, useContext, useState } from "react";
import { FaCog, FaShip } from "react-icons/fa";

export const Theme = createContext("plain");

export function Themed(): JSX.Element {
  const theme = useContext(Theme);
  return <Field label="Theme">{theme}</Field>;
}

export class Counter extends React.Component<{}, { n: number }> {
  state = { n: 0 };
  render() {
    return <DialogButton onClick={() => this.setState({ n: this.state.n + 1 })}>{`Count ${this.state.n}`}</DialogButton>;
  }
}

export function Extras(): JSX.Element {
  const [tab, setTab] = useState("one");
  return (
    <Focusable flow-children="horizontal">
      <Spinner />
      <ProgressBarWithInfo nProgress={40} sOperationText="Working" />
      <Tabs activeTab={tab} onShowTab={setTab} tabs={[{ id: "one", title: "One", content: <div>First tab</div> }, { id: "two", title: "Two", content: <div>Second tab</div> }]} />
      <Field label="Status" description="from the field">
        <DialogButton onClick={() => undefined}>Inner</DialogButton>
      </Field>
      <SidebarNavigation pages={[{ title: "A", content: <span>Page A</span> }, { title: "B", content: <span>Page B</span> }]} />
      <FaShip />
      <FaCog />
    </Focusable>
  );
}
