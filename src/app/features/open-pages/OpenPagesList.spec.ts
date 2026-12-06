import { flushPromises, shallowMount } from '@vue/test-utils';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { computed, defineComponent, ref } from 'vue';

import NewTabActions from './NewTabActions.vue';
import OpenPagesList from './OpenPagesList.vue';

import MemoLinkRow from '~/app/scaffold/SidebarMenu/MemoLinkRow.vue';
import { iconKey } from '~/utils/icon';

const { markDoneForToday, toast, openPagesStore, route, routerReplace } = vi.hoisted(() => ({
  markDoneForToday: vi.fn(),
  toast: { add: vi.fn() },
  openPagesStore: {
    tabs: { value: [{
      id: 'tab-1',
      workspaceSlug: 'workspace',
      memoSlug: 'memo' as string | null,
      routePath: undefined as string | undefined,
      hash: '',
      title: 'Parent/Memo',
      createdAt: 1,
    }] },
    activeTabIds: { value: { workspace: 'tab-1' } as Record<string, string | null> },
    activate: vi.fn(),
    close: vi.fn(),
    createTab: vi.fn(),
    openOrActivatePageTab: vi.fn(),
    reorder: vi.fn(),
  },
  route: {
    path: '/workspace/memo',
    query: {} as Record<string, string>,
  },
  routerReplace: vi.fn(async () => {}),
}));

vi.mock('~/resources/command', () => ({ command: { focusDailyState: { markDoneForToday } } }));

vi.mock('pinia', () => ({
  storeToRefs: () => ({
    tabs: openPagesStore.tabs,
    activeTabIds: openPagesStore.activeTabIds,
  }),
}));

vi.mock('./openPagesStore', () => ({
  useOpenPagesStore: () => openPagesStore,
}));

vi.mock('~/app/features/memo-browsing', () => ({
  useWorkspaceMemosReadModel: vi.fn(),
}));

const ButtonStub = defineComponent({
  inheritAttrs: false,
  template: '<button v-bind="$attrs"><slot /></button>',
});

describe('OpenPagesList', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    openPagesStore.tabs.value = [{
      id: 'tab-1',
      workspaceSlug: 'workspace',
      memoSlug: 'memo',
      routePath: undefined,
      hash: '',
      title: 'Parent/Memo',
      createdAt: 1,
    }];
    openPagesStore.activeTabIds.value = { workspace: 'tab-1' };
    route.path = '/workspace/memo';
    route.query = {};
    vi.stubGlobal('useRouter', () => ({ replace: routerReplace }));
    vi.stubGlobal('useRoute', () => route);
    vi.stubGlobal('useToast', () => toast);
    vi.stubGlobal('computed', computed);
    vi.stubGlobal('ref', ref);
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('uses the shared sidebar item styling and keeps close inside the item', () => {
    const wrapper = shallowMount(OpenPagesList, {
      props: { workspaceSlug: 'workspace' },
      global: {
        stubs: {
          AppButton: ButtonStub,
          IconButton: ButtonStub,
          SidebarMemoLabel: false,
        },
      },
    });

    const item = wrapper.get('.open-pages__drop-target');
    expect(item.classes()).toContain('is-active');
    const memoLink = wrapper.findComponent(MemoLinkRow);
    expect(memoLink.exists()).toBe(true);
    expect(memoLink.props()).toMatchObject({
      memoTitle: 'Parent/Memo',
      active: true,
    });
    expect(memoLink.attributes('aria-current')).toBe('page');
    expect(memoLink.classes()).toContain('open-pages__tab-link--selected');
    const closeOverlay = item.get('.open-pages__close');
    expect(closeOverlay.element.tagName).toBe('SPAN');
    expect(closeOverlay.find('button').exists()).toBe(true);
    expect(closeOverlay.classes()).toEqual(expect.arrayContaining([
      'absolute',
      'inset-y-0',
      'flex',
      'items-center',
    ]));
    expect(wrapper.findComponent(NewTabActions).props('workspaceSlug')).toBe('workspace');
  });

  const focusMemo = { slug_title: 'focus-memo', title: 'Parent/Focus memo' };
  const mountFocusList = () => shallowMount(OpenPagesList, {
    props: { workspaceSlug: 'workspace', focusMemos: [focusMemo] },
    global: { stubs: { IconButton: ButtonStub } },
  });

  it('keeps every Focus memo visible without creating tabs until selected', async () => {
    const wrapper = mountFocusList();
    const memos = Array.from({ length: 12 }, (_, index) => ({ slug_title: `focus-${index}`, title: `Focus ${index}` }));
    await wrapper.setProps({ focusMemos: memos });
    expect(wrapper.findAll('.open-pages__focus-item')).toHaveLength(12);
    expect(openPagesStore.openOrActivatePageTab).not.toHaveBeenCalled();
    await wrapper.get('.open-pages__focus-item').findComponent(MemoLinkRow).trigger('click');
    expect(openPagesStore.openOrActivatePageTab).toHaveBeenCalledWith('workspace', { memoSlug: 'focus-0', title: 'Focus 0' });
    expect(routerReplace).toHaveBeenCalledWith('/workspace/focus-0');
    wrapper.unmount();
  });

  it('shows an open Focus memo once and activates its existing tab', async () => {
    const wrapper = mountFocusList();
    await wrapper.setProps({ focusMemos: [{ slug_title: 'memo', title: 'Parent/Memo' }] });
    expect(wrapper.findAllComponents(MemoLinkRow)).toHaveLength(1);
    expect(wrapper.findComponent(MemoLinkRow).props('active')).toBe(true);
    expect(wrapper.find('.open-pages__close').exists()).toBe(false);
    await wrapper.findComponent(MemoLinkRow).trigger('click');
    expect(openPagesStore.activate).toHaveBeenCalledWith('workspace', 'tab-1');
    expect(openPagesStore.openOrActivatePageTab).not.toHaveBeenCalled();
    await wrapper.setProps({ focusMemos: [] });
    expect(wrapper.find('.open-pages__focus-list').exists()).toBe(false);
    expect(wrapper.find('.open-pages__close').exists()).toBe(true);
    expect(openPagesStore.close).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it('marks a memo done without navigating and prevents duplicate requests', async () => {
    let finish!: () => void;
    markDoneForToday.mockReturnValueOnce(new Promise<void>(resolve => finish = resolve));
    const wrapper = mountFocusList();
    const done = wrapper.get('[aria-label="Done for today"]');
    await done.trigger('click');
    expect(done.attributes('disabled')).toBeDefined();
    await done.trigger('click');
    expect(markDoneForToday).toHaveBeenCalledExactlyOnceWith('workspace', 'focus-memo');
    expect(routerReplace).not.toHaveBeenCalled();
    finish();
    await flushPromises();
    expect(done.attributes('disabled')).toBeUndefined();
    wrapper.unmount();
  });

  it('keeps the memo available and reports a failed completion', async () => {
    markDoneForToday.mockRejectedValueOnce(new Error('Offline'));
    const warning = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const wrapper = mountFocusList();
    try {
      await wrapper.get('[aria-label="Done for today"]').trigger('click');
      await flushPromises();
      expect(toast.add).toHaveBeenCalledWith(expect.objectContaining({ title: 'Failed to mark done for today.', color: 'error' }));
      expect(wrapper.find('.open-pages__focus-item').exists()).toBe(true);
      expect(wrapper.get('[aria-label="Done for today"]').attributes('disabled')).toBeUndefined();
    }
    finally {
      wrapper.unmount();
      warning.mockRestore();
    }
  });

  it('navigates to an existing new-tab start page', async () => {
    openPagesStore.tabs.value = [{
      id: 'tab-new',
      workspaceSlug: 'workspace',
      memoSlug: null,
      routePath: '/_new-tab',
      hash: '',
      title: 'New tab',
      createdAt: 2,
    }];
    openPagesStore.activeTabIds.value = { workspace: 'tab-new' };

    const wrapper = shallowMount(OpenPagesList, {
      props: { workspaceSlug: 'workspace' },
      global: {
        stubs: {
          AppButton: ButtonStub,
          IconButton: ButtonStub,
          SidebarMemoLabel: false,
        },
      },
    });

    await wrapper.findComponent(MemoLinkRow).trigger('click');
    await Promise.resolve();

    expect(wrapper.findComponent(MemoLinkRow).props('icon')).toBe(iconKey.add);
    expect(routerReplace).toHaveBeenCalledWith('/workspace/_new-tab');
  });

  it.each([
    '/workspace/_focus',
    '/workspace/_bookmarks',
    '/workspace/_kanban',
  ])('shows no memo tab as active on the fixed workspace view %s', (path) => {
    route.path = path;

    const wrapper = shallowMount(OpenPagesList, {
      props: { workspaceSlug: 'workspace' },
      global: {
        stubs: {
          AppButton: ButtonStub,
          IconButton: ButtonStub,
          SidebarMemoLabel: false,
        },
      },
    });

    expect(wrapper.get('.open-pages__drop-target').classes()).not.toContain('is-active');
    expect(wrapper.findComponent(MemoLinkRow).props('active')).toBe(false);
    expect(openPagesStore.activeTabIds.value.workspace).toBe('tab-1');
  });

  it('uses the same close result as the keyboard shortcut', async () => {
    const fallbackTab = {
      id: 'tab-2',
      workspaceSlug: 'workspace',
      memoSlug: 'next',
      routePath: undefined,
      hash: '',
      title: 'Next',
      createdAt: 2,
    };
    openPagesStore.close.mockReturnValueOnce({ wasActive: true, fallbackTab });

    const wrapper = shallowMount(OpenPagesList, {
      props: { workspaceSlug: 'workspace' },
      global: {
        stubs: {
          AppButton: ButtonStub,
          IconButton: ButtonStub,
          SidebarMemoLabel: false,
        },
      },
    });

    await wrapper.get('.open-pages__close button').trigger('click');
    await Promise.resolve();

    expect(openPagesStore.close).toHaveBeenCalledWith('workspace', 'tab-1');
    expect(routerReplace).toHaveBeenCalledWith('/workspace/next');
  });

  it('returns to the fixed-view opener when its child tab closes', async () => {
    openPagesStore.close.mockReturnValueOnce({
      wasActive: true,
      fallbackTab: null,
      openerPage: { memoSlug: null, routePath: '/_focus', title: 'Focus' },
    });

    const wrapper = shallowMount(OpenPagesList, {
      props: { workspaceSlug: 'workspace' },
      global: {
        stubs: {
          AppButton: ButtonStub,
          IconButton: ButtonStub,
          SidebarMemoLabel: false,
        },
      },
    });

    await wrapper.get('.open-pages__close button').trigger('click');
    await Promise.resolve();

    expect(routerReplace).toHaveBeenCalledWith('/workspace/_focus');
  });
});
