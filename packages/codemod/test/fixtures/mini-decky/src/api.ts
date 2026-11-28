// SPDX-License-Identifier: MIT
import { callable, call } from "@decky/api";

export const NEWS_API = "https://api.example.com/v1";
export const add = callable<[first: number, second: number], number>("add");
export const setTdp = callable<[watts: number], boolean>("set_tdp");
export const getSetting = callable<[key: string, def: unknown], unknown>("get_setting");
export const restart = () => call<[], void>("restart_service");
