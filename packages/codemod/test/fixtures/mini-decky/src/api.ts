// SPDX-License-Identifier: MIT
import { callable, call } from "@decky/api";

export const NEWS_API = "https://api.example.com/v1";
export const scale = callable<[value: number, factor: number], number>("scale");
export const setTdp = callable<[watts: number], boolean>("set_tdp");
export const getSetting = callable<[key: string, def: unknown], unknown>("get_setting");
export const restart = () => call<[], void>("restart_service");
