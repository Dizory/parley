import { invoke, isTauri } from '@tauri-apps/api/core';

export type Room = {id: string; name: string; encrypted: boolean; invited: boolean};
export type Message = {id: string; sender: string; body: string; timestamp: number};
export type Binding = {roomId: string; alias: string; threadId: string; senders: string[]};
export type Delivery = {
  id: string; roomId: string; eventId: string; senderId: string;
  alias: string; threadId: string; createdAt: number;
  state: 'Pending'|'Sending'|'Queued'|'Uncertain'|'Failed';
};
export const isAndroid = /Android/i.test(navigator.userAgent);
export const isDesktop = isTauri() && !isAndroid;

export const matrix = {
  deliveries: () => isDesktop ? invoke<Delivery[]>('deliveries') : Promise.resolve([] as Delivery[]),
  resolve: (id:string, delivered:boolean) => invoke<void>('resolve_delivery', {id,delivered}),
  registerMcp: () => invoke<void>('register_mcp'),
  session: () => invoke<string|null>('session'),
  login: (homeserver:string, user:string, password:string) => invoke<string>('login', {homeserver,user,password}),
  logout: () => invoke<void>('logout'),
  sync: () => invoke<Room[]>('sync_rooms'),
  messages: (roomId:string) => invoke<Message[]>('messages', {roomId}),
  send: (roomId:string, body:string) => invoke<void>('send', {roomId,body}),
  create: (name:string) => invoke<string>('create_room', {name}),
  invite: (roomId:string,userId:string) => invoke<void>('invite', {roomId,userId}),
  join: (roomId:string) => invoke<void>('join', {roomId}),
  bindings: () => isDesktop ? invoke<Binding[]>('bindings') : Promise.resolve([] as Binding[]),
  bind: (binding:Binding) => invoke<void>('bind', {binding}),
  unbind: (roomId:string,alias:string) => invoke<void>('unbind', {roomId,alias}),
  setLocale: (lang:string) => isDesktop ? invoke<void>('set_locale', {lang}) : Promise.resolve(),
};
