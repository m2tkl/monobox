import { enableAutoUnmount, flushPromises, shallowMount } from '@vue/test-utils';
import { Storage } from 'happy-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { computed, defineComponent, nextTick, onMounted, ref } from 'vue';

import SidebarMenu from './Index.vue';

import { OpenPagesList } from '~/app/features/open-pages';

const { focusListVM, invoke, nativeOrder, openPagesStore, route, router, toast } = vi.hoisted(() => ({
  invoke: vi.fn(),
  nativeOrder: { value: null as string[] | null },
  toast: { add: vi.fn() },
  focusListVM: {
    value: {
      data: { activeItems: [{ id: 1 }, { id: 2 }, { id: 3 }] },
    },
  },
  openPagesStore: {
    openOrActivatePageTab: vi.fn(),
  },
  route: {
    path: '/workspace/_focus',
    params: { workspace: 'workspace', memo: '_focus' },
  },
  router: { replace: vi.fn(async () => {}) },
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke }));

vi.mock('~/app/features/memo-browsing', () => ({
  useFocusListReadModel: () => focusListVM,
}));

vi.mock('~/app/features/open-pages/openPagesStore', () => ({
  useOpenPagesStore: () => openPagesStore,
}));

vi.mock('./WorkspaceSwitcher.vue', () => ({
  default: { template: '<div />' },
}));

vi.mock('~/app/features/open-pages', () => ({
  OpenPagesList: { props: ['focusMemos'], template: '<div />' },
}));

vi.mock('~/app/scaffold/ThemeToggle.vue', () => ({
  default: { template: '<div />' },
}));

const ButtonStub = defineComponent({
  props: {
    label: { type: String, default: '' },
  },
  template: '<button><span>{{ label }}</span><slot name="trailing" /></button>',
});

enableAutoUnmount(afterEach);

describe('SidebarMenu', () => {
  beforeEach(() => {
    vi.stubGlobal('localStorage', new Storage());
    focusListVM.value.data.activeItems = [{ id: 1 }, { id: 2 }, { id: 3 }];
    route.path = '/workspace/_focus';
    route.params.memo = '_focus';
    vi.clearAllMocks();
    nativeOrder.value = null;
    invoke.mockImplementation(async (name, payload) => {
      if (name === 'set_sidebar_action_order') {
        nativeOrder.value = [...payload.args.order];
      }
      else if (name !== 'get_app_config') {
        throw new Error(`Unexpected command: ${name}`);
      }
      return { sidebar_action_order: nativeOrder.value };
    });
    vi.stubGlobal('computed', computed);
    vi.stubGlobal('ref', ref);
    const state = new Map<string, ReturnType<typeof ref>>();
    vi.stubGlobal('useState', (key: string, init: () => unknown) => {
      if (!state.has(key)) state.set(key, ref(init()));
      return state.get(key);
    });
    vi.stubGlobal('onMounted', onMounted);
    vi.stubGlobal('useRoute', () => route);
    vi.stubGlobal('useRouter', () => router);
    vi.stubGlobal('useToast', () => toast);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('shows and navigates the active fixed Focus action without creating a tab', async () => {
    const wrapper = shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: {
        stubs: {
          AppButton: ButtonStub,
          NuxtLink: true,
          OpenPagesList: true,
          ThemeToggle: true,
          UIcon: true,
          WorkspaceSwitcher: true,
        },
      },
    });

    const focusAction = wrapper.findAll('.sidebar-primary-link')[0];
    expect(focusAction?.text()).toBe('Focus3');
    expect(focusAction?.attributes('aria-label')).toBe('Focus (3)');
    expect(focusAction?.classes()).toContain('sidebar-primary-link--active');
    expect(wrapper.findComponent(OpenPagesList).props('focusMemos')).toEqual(focusListVM.value.data.activeItems);

    await focusAction?.trigger('click');

    expect(openPagesStore.openOrActivatePageTab).not.toHaveBeenCalled();
    expect(router.replace).toHaveBeenCalledWith('/workspace/_focus');
  });

  it('shows Files and Calendar as fixed workspace actions', () => {
    const wrapper = shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: {
        stubs: {
          AppButton: ButtonStub,
          NuxtLink: true,
          OpenPagesList: true,
          ThemeToggle: true,
          UIcon: true,
          WorkspaceSwitcher: true,
        },
      },
    });

    expect(wrapper.findAll('.sidebar-primary-link').map(item => item.text()))
      .toEqual(['Focus3', 'Bookmarks', 'Kanban', 'Files', 'Calendar']);
  });

  it('restores and persists a reordered action list', async () => {
    localStorage.setItem(
      'monobox:sidebar-action-order',
      JSON.stringify(['calendar', 'files', 'focus', 'bookmarks', 'kanban']),
    );
    const wrapper = shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: {
        stubs: {
          AppButton: ButtonStub,
          NuxtLink: true,
          OpenPagesList: true,
          ThemeToggle: true,
          UIcon: true,
          WorkspaceSwitcher: true,
        },
      },
    });
    await flushPromises();

    const items = wrapper.findAll('.sidebar-primary-item');
    expect(items.map(item => item.text())).toEqual([
      'Calendar', 'Files', 'Focus3', 'Bookmarks', 'Kanban',
    ]);
    expect(items.every(item => item.attributes('draggable') === 'true')).toBe(true);

    const calendar = items[0];
    const focus = items[2];
    Object.defineProperty(focus?.element, 'getBoundingClientRect', {
      value: () => ({ top: 0, height: 20 }),
    });
    await calendar?.trigger('dragstart');
    await focus?.trigger('dragover', { clientY: 20 });
    await focus?.trigger('drop');
    await nextTick();

    await flushPromises();
    expect(nativeOrder.value)
      .toEqual(['files', 'focus', 'calendar', 'bookmarks', 'kanban']);
    expect(invoke).toHaveBeenCalledWith('set_sidebar_action_order', {
      args: { order: ['calendar', 'files', 'focus', 'bookmarks', 'kanban'] },
    });
  });

  it('restores the order after restarting with a fresh WebView storage', async () => {
    const mountMenu = () => shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: {
        stubs: {
          AppButton: ButtonStub,
          NuxtLink: true,
          OpenPagesList: true,
          ThemeToggle: true,
          UIcon: true,
          WorkspaceSwitcher: true,
        },
      },
    });
    const wrapper = mountMenu();
    await flushPromises();

    const items = wrapper.findAll('.sidebar-primary-item');
    const calendar = items[4]!;
    const focus = items[0]!;
    vi.spyOn(focus.element, 'getBoundingClientRect').mockReturnValue({
      top: 0, height: 20,
    } as DOMRect);
    await calendar.trigger('dragstart');
    await focus.trigger('dragover', { clientY: 0 });
    focus.element.dispatchEvent(new Event('drop', { bubbles: true, cancelable: true }));
    wrapper.unmount();
    await flushPromises();
    vi.stubGlobal('localStorage', new Storage());

    const reopened = mountMenu();
    await flushPromises();
    expect(reopened.findAll('.sidebar-primary-link').map(item => item.text()))
      .toEqual(['Calendar', 'Focus3', 'Bookmarks', 'Kanban', 'Files']);
    expect(nativeOrder.value)
      .toEqual(['calendar', 'focus', 'bookmarks', 'kanban', 'files']);
    reopened.unmount();
  });

  it('prefers the saved app config over an older WebView order', async () => {
    nativeOrder.value = ['files', 'calendar', 'focus', 'kanban', 'bookmarks'];
    localStorage.setItem('monobox:sidebar-action-order', '["calendar","focus"]');
    const wrapper = shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: {
        stubs: { AppButton: ButtonStub, NuxtLink: true, UIcon: true },
      },
    });
    await flushPromises();

    expect(wrapper.findAll('.sidebar-primary-link').map(item => item.text()))
      .toEqual(['Files', 'Calendar', 'Focus3', 'Kanban', 'Bookmarks']);
    expect(invoke).not.toHaveBeenCalledWith('set_sidebar_action_order', expect.anything());
  });

  it('waits for the saved order before allowing reordering', async () => {
    let resolveConfig!: (value: unknown) => void;
    invoke.mockReturnValueOnce(new Promise(resolve => resolveConfig = resolve));
    const wrapper = shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: {
        stubs: { AppButton: ButtonStub, NuxtLink: true, UIcon: true },
      },
    });
    expect(wrapper.findAll('.sidebar-primary-item').every(item => item.attributes('draggable') === 'false'))
      .toBe(true);

    resolveConfig({ sidebar_action_order: ['calendar', 'focus'] });
    await flushPromises();
    expect(wrapper.findAll('.sidebar-primary-item').every(item => item.attributes('draggable') === 'true'))
      .toBe(true);
    expect(wrapper.findAll('.sidebar-primary-link').map(item => item.text()))
      .toEqual(['Calendar', 'Focus3', 'Bookmarks', 'Kanban', 'Files']);
  });

  it('keeps the saved order throughout the sidebar remount when opening Focus', async () => {
    nativeOrder.value = ['calendar', 'files', 'focus', 'bookmarks', 'kanban'];
    route.path = '/workspace/memo';
    route.params.memo = 'memo';
    const mountMenu = () => shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: { stubs: { AppButton: ButtonStub, NuxtLink: true, UIcon: true } },
    });
    const original = mountMenu();
    await flushPromises();
    const savedOrder = original.findAll('.sidebar-primary-link').map(item => item.text());
    await original.get('[aria-label="Focus (3)"]').trigger('click');
    expect(router.replace).toHaveBeenCalledWith('/workspace/_focus');
    original.unmount();
    route.path = '/workspace/_focus';
    route.params.memo = '_focus';

    let resolveConfig!: (value: unknown) => void;
    invoke.mockReturnValueOnce(new Promise(resolve => resolveConfig = resolve));
    const reopened = mountMenu();
    try {
      // The first frame must already match the previous page while IPC is pending.
      expect(reopened.findAll('.sidebar-primary-link').map(item => item.text())).toEqual(savedOrder);
    }
    finally {
      resolveConfig({ sidebar_action_order: nativeOrder.value });
      await flushPromises();
      reopened.unmount();
    }
  });

  it('reports a failed save instead of silently losing the order on restart', async () => {
    const wrapper = shallowMount(SidebarMenu, {
      props: { isOpen: true },
      global: {
        stubs: { AppButton: ButtonStub, NuxtLink: true, UIcon: true },
      },
    });
    await flushPromises();
    invoke.mockRejectedValueOnce('Config is read-only');
    const warning = vi.spyOn(console, 'warn').mockImplementation(() => {});
    try {
      const items = wrapper.findAll('.sidebar-primary-item');
      const focus = items[0]!;
      vi.spyOn(focus.element, 'getBoundingClientRect').mockReturnValue({
        top: 0, height: 20,
      } as DOMRect);
      await items[4]!.trigger('dragstart');
      await focus.trigger('dragover', { clientY: 0 });
      await focus.trigger('drop');
      await flushPromises();

      expect(toast.add).toHaveBeenCalledWith({
        title: 'Failed to save sidebar order.',
        description: 'Config is read-only',
        color: 'error',
      });
    }
    finally {
      warning.mockRestore();
    }
  });
});
