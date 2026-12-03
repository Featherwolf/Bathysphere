// SPDX-License-Identifier: MIT
/**
 * @bathysphere/sdk: write Bathysphere plugins.
 *
 * - {@link definePlugin}: register render functions, commands, menu actions and lifecycle hooks.
 * - {@link host}: typed access to every broker method (storage, files, network, Steam, game files,
 *   launch options, system, sensors, dialogs, modals, ...).
 * - {@link ui} and the capitalised components (`Panel`, `Button`, ...): build UI trees; or use JSX
 *   with `jsxImportSource: "@bathysphere/sdk"`.
 *
 * Runs inside the sandboxed QuickJS runtime and uses nothing but `globalThis.__bathys` and the
 * globals SPEC §5.2 lists.
 */

/** Host API version this SDK is written against (SPEC §3.2 `api`; declare `"api": "^1.2"`). */
export const HOST_API_VERSION = "1.2.0";

export { definePlugin, refresh, currentPlugin } from "./plugin.js";
export type {
  ActivateContext,
  CommandContext,
  GamePageSectionContext,
  MaybePromise,
  MenuContext,
  ModalContext,
  ModalHandle,
  ModalRender,
  OpenSurface,
  PanelContext,
  PluginDefinition,
  PluginHandle,
  QuickAccessTabContext,
  RenderFunction,
  RouteContext,
  SettingsChange,
  SurfaceContext,
  SurfaceRef,
} from "./plugin.js";

export { host, call } from "./host.js";
export type {
  ConfirmOptions,
  DialogText,
  FsData,
  FsReadOptions,
  FsWriteOptions,
  GameFilesFindOptions,
  GameFilesReadOptions,
  Host,
  HomeReadOptions,
  Toast,
} from "./host.js";

export { declaredLayers, PERMISSION_BASE_LAYER, robustness } from "./layers.js";
export type { Robustness } from "./layers.js";

export { FETCH_METHODS, FetchHeaders, FetchResponse } from "./fetch.js";
export type { BodyInput, FetchInit, FetchResponseInit, HeadersInput } from "./fetch.js";

export { isEventName } from "./events.js";
export type { EventListener, Unsubscribe } from "./events.js";

export { ERROR_CODES, HostError, isErrorCode, isHostError } from "./errors.js";
export type { ErrorCode, HostErrorOptions } from "./errors.js";

export { log, runtime } from "./bridge.js";
export type { BathysBridge, InvokeHandler, LogLevel } from "./bridge.js";

export { decodeBase64, encodeBase64, utf8Decode, utf8Encode } from "./encoding.js";

export { ui } from "./ui/builders.js";
export type { ContainerBuilder, ContainerBuilderProps, RequiredPropsContainerBuilder, TextBuilder } from "./ui/builders.js";
export { asset } from "./ui/asset.js";
export {
  Badge,
  Button,
  Callout,
  Card,
  Chips,
  Code,
  Column,
  Divider,
  Field,
  Image,
  Instructions,
  List,
  ListItem,
  MediaGallery,
  Panel,
  Progress,
  RichText,
  Row,
  Section,
  Select,
  Setting,
  Skeleton,
  Slider,
  Spacer,
  Tabs,
  Tags,
  Text,
  TextField,
  Toggle,
  Video,
} from "./ui/components.js";
export { createElement, createElement as h, Fragment } from "./ui/jsx.js";
export type { Component } from "./ui/jsx.js";
export { isElement } from "./ui/create.js";
export { LIMITS, serializeTree, toWellFormed, TreeError } from "./ui/serialize.js";
export type { AnyHandler, SerializedTree } from "./ui/serialize.js";
export {
  containsFocusable,
  hostnameProblem,
  isFocusableNode,
  isFormatChar,
  isHandlerId,
  mediaUrlProblem,
  NODE_PROPS,
  treeContextFromManifest,
  validateWireTree,
  webUrlProblem,
} from "./ui/validate.js";
export type { TreeContext, TreeErrorCode, TreeStats } from "./ui/validate.js";
export { FRAGMENT, ICON_NAMES, NODE_TYPES } from "./ui/nodes.js";
export type * from "./ui/nodes.js";
export type * from "./ui/props.js";

export { EVENT_NAMES, EVENT_PERMISSIONS, LEASED_KNOBS, PERMISSIONS, SURFACE_KINDS } from "./types.js";
export type * from "./types.js";
