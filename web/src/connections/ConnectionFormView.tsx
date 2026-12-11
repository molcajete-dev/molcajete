import {useState, type FormEvent} from 'react';
import {HStack, StackItem, VStack} from '@astryxdesign/core/Stack';
import {Grid} from '@astryxdesign/core/Grid';
import {TextInput} from '@astryxdesign/core/TextInput';
import {Selector} from '@astryxdesign/core/Selector';
import {Banner} from '@astryxdesign/core/Banner';
import {Divider} from '@astryxdesign/core/Divider';
import {Heading} from '@astryxdesign/core/Heading';
import {Switch} from '@astryxdesign/core/Switch';
import {Tab, TabList} from '@astryxdesign/core/TabList';
import {Badge} from '@astryxdesign/core/Badge';
import {Button} from '@astryxdesign/core/Button';
import {Text} from '@astryxdesign/core/Text';
import {Collapsible} from '@astryxdesign/core/Collapsible';
import {
  api,
  errorMessage,
  type Connection,
  type Folder,
  type PluginFieldOption,
  type PluginProtocol,
} from '../api';
import {useI18n} from '../i18n';
import {isTerminal} from '../session/terminal';
import {useApiData} from '../useApiData';
import {FormActions, FormDrawerLayout} from '../shell/FormDrawer';
import {getProtocols, protocolInfo, resolveFieldOptions, type ParameterField} from './protocols';
import {
  applyPluginParameters,
  changeProtocol,
  clearSecret,
  countVisualEffects,
  keepSecret,
  secretState,
  slugify,
  tabBadgeCounts,
  toConnection,
  type ConnectionForm,
  type ConnectionTab,
} from './connectionForm';
import ParameterInput, {type StoredSecret} from './ParameterInput';
import AdvancedSettings from './AdvancedSettings';
import {folderOptions} from './tree';
import RecordingSettings from './RecordingSettings';
import RdpClientSettings from './RdpClientSettings';
import JumpHostSettings from './JumpHostSettings';
import FileTransferSettings from './FileTransferSettings';
import PluginSetupActions from './PluginSetupActions';
import {fileTransferSwitch} from './fileTransfer';

const FORM_ID = 'connection-form';

type Props = {
  isNew: boolean;
  initial: ConnectionForm;
  folders: Folder[];
  plugins: readonly PluginProtocol[];
  onClose: () => void;
  onSaved: (connection: Connection) => void;
};

export default function ConnectionFormView({isNew, initial, folders, plugins, onClose, onSaved}: Props) {
  const {locale, t} = useI18n();
  const [form, setForm] = useState(initial);
  const [activeTab, setActiveTab] = useState<ConnectionTab>('connection');
  const [isIdEdited, setIsIdEdited] = useState(false);
  const [isIdExpanded, setIsIdExpanded] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const [error, setError] = useState('');
  const [fieldOptionsState, setFieldOptionsState] = useState<{
    protocol: string;
    options: Record<string, PluginFieldOption[]>;
  }>({protocol: initial.protocol, options: {}});
  const gatewaySettings = useApiData(api.settings);
  const isRecordingOffInGateway = gatewaySettings.status === 'ready' && !gatewaySettings.data.recordings;

  const update = (patch: Partial<ConnectionForm>) => setForm(f => ({...f, ...patch}));
  // A new connection's id follows its name until the id is edited by hand.
  const changeName = (name: string) => update(isNew && !isIdEdited ? {name, id: slugify(name)} : {name});
  const protocols = getProtocols(t, plugins, locale);
  const protocol = protocolInfo(form.protocol, t, plugins, locale);
  const isPlugin = Boolean(protocol.pluginId);
  const canRecord = !isPlugin || Boolean(protocol.capabilities?.recording);
  const hasFeaturesTab = Boolean(fileTransferSwitch(form.protocol)) || canRecord || form.protocol === 'rdp';
  const currentTab = activeTab === 'features' && !hasFeaturesTab ? 'connection' : activeTab;
  const activeFieldOptions = fieldOptionsState.protocol === form.protocol ? fieldOptionsState.options : {};
  const connectionFields = protocol.fields.filter(field => !field.section);
  const securityFields = protocol.fields.filter(field => field.section === 'security');
  const displayFields = protocol.fields.filter(field => field.section === 'display');
  const visualEffects = protocol.fields.filter(field => field.section === 'visual-effects');
  const inputFields = protocol.fields.filter(field => field.section === 'input');
  const devicesFields = protocol.fields.filter(field => field.section === 'devices');

  const hostnameField = connectionFields.find(field => field.name === 'hostname');
  const portField = connectionFields.find(field => field.name === 'port');
  const remainingConnectionFields = connectionFields.filter(
    field => field.name !== 'hostname' && field.name !== 'port',
  );
  const usernameField =
    form.protocol === 'rdp' ? remainingConnectionFields.find(field => field.name === 'username') : undefined;
  const domainField =
    form.protocol === 'rdp' ? remainingConnectionFields.find(field => field.name === 'domain') : undefined;
  const afterRdpIdentityFields =
    form.protocol === 'rdp'
      ? remainingConnectionFields.filter(field => field.name !== 'username' && field.name !== 'domain')
      : remainingConnectionFields;

  const counts = tabBadgeCounts(form, plugins);
  const visualEffectCount = countVisualEffects(form, plugins);
  const countBadge = (count: number) =>
    count > 0 ? <Badge variant="neutral" label={String(count)} /> : undefined;

  const showIdInput = isIdExpanded || isIdEdited || (form.name.trim() !== '' && !form.id.trim());

  const storedSecret = (name: string): StoredSecret | undefined => {
    const state = secretState(form, name);
    if (state === 'none') return undefined;
    return {
      state,
      onClear: () => setForm(f => clearSecret(f, name)),
      onKeep: () => setForm(f => keepSecret(f, name)),
    };
  };
  const parameterInput = (field: ParameterField, width?: number | string) => {
    const dynamicOptions = activeFieldOptions[field.name];
    const resolvedField = dynamicOptions
      ? {...field, options: resolveFieldOptions(dynamicOptions, locale)}
      : field;
    return (
      <ParameterInput
        key={`${form.protocol}:${field.name}`}
        field={resolvedField}
        value={form.fields[field.name] ?? ''}
        onChange={value => update({fields: {...form.fields, [field.name]: value}})}
        secret={storedSecret(field.name)}
        width={width}
      />
    );
  };

  const save = async (event: FormEvent) => {
    event.preventDefault();
    const result = toConnection(form, t, plugins);
    if (!result.ok) {
      setError(result.reason);
      setActiveTab(result.tab);
      return;
    }
    setError('');
    setIsSaving(true);
    try {
      const request = isNew ? api.createConnection : api.updateConnection;
      onSaved(await request(result.connection));
    } catch (err) {
      setError(errorMessage(err));
      setIsSaving(false);
    }
  };

  return (
    <FormDrawerLayout
      title={isNew ? t('connections.drawer.newTitle') : t('connections.drawer.editTitle')}
      subtitle={isNew ? undefined : form.id}
      onClose={onClose}
      tabs={
        <TabList
          value={currentTab}
          onChange={v => setActiveTab(v as ConnectionTab)}
          role="tablist"
          hasDivider>
          <Tab
            value="connection"
            label={t('connections.tabs.connection')}
            panelId="connection-panel-connection"
          />
          <Tab
            value="display"
            label={t('connections.tabs.display')}
            panelId="connection-panel-display"
            endContent={countBadge(counts.display)}
          />
          {hasFeaturesTab && (
            <Tab
              value="features"
              label={t('connections.tabs.features')}
              panelId="connection-panel-features"
              endContent={countBadge(counts.features)}
            />
          )}
          <Tab
            value="advanced"
            label={t('connections.tabs.advanced')}
            panelId="connection-panel-advanced"
            endContent={countBadge(counts.advanced)}
          />
        </TabList>
      }
      footer={
        <FormActions
          formId={FORM_ID}
          submitLabel={isNew ? t('connections.drawer.createSubmit') : t('common.save')}
          isSaving={isSaving}
          onCancel={onClose}
        />
      }>
      <form id={FORM_ID} onSubmit={save} noValidate>
        <VStack gap={5}>
          {error && <Banner status="error" title={error} />}

          <VStack gap={5} id={`connection-panel-${currentTab}`} role="tabpanel">
            {currentTab === 'connection' && (
              <>
                <VStack gap={4}>
                  <TextInput
                    label={t('common.name')}
                    value={form.name}
                    onChange={changeName}
                    isRequired
                    hasAutoFocus={isNew}
                  />
                  {isNew &&
                    (showIdInput ? (
                      <TextInput
                        label={t('connections.form.idLabel')}
                        description={t('connections.form.idDescription')}
                        value={form.id}
                        onChange={id => {
                          setIsIdEdited(true);
                          update({id});
                        }}
                        autoCapitalize="none"
                        hasSpellCheck={false}
                        hasAutoFocus={isIdExpanded && !isIdEdited}
                        isRequired
                      />
                    ) : (
                      <HStack gap={2} hAlign="between" vAlign="center">
                        <Text color="secondary">
                          {t('connections.form.idPreview', {
                            id: form.id || t('connections.form.idAuto'),
                          })}
                        </Text>
                        <Button
                          label={t('connections.form.editId')}
                          variant="ghost"
                          size="sm"
                          onClick={() => setIsIdExpanded(true)}
                        />
                      </HStack>
                    ))}
                  <Selector
                    label={t('connections.form.protocolLabel')}
                    value={form.protocol}
                    onChange={value => value && setForm(f => changeProtocol(f, value, isNew, plugins))}
                    options={protocols.map(p => ({value: p.value, label: p.label}))}
                  />
                  {isNew && folders.length > 0 && (
                    <Selector
                      label={t('connections.form.folderLabel')}
                      description={t('connections.form.folderDescription')}
                      value={form.parentId}
                      onChange={value => update({parentId: value ?? ''})}
                      options={[
                        {value: '', label: t('connections.form.topLevel')},
                        ...folderOptions(folders),
                      ]}
                      hasSearch
                      searchPlaceholder={t('access.searchFolders')}
                    />
                  )}
                </VStack>

                <Divider />

                <VStack gap={4}>
                  <Heading level={3}>
                    {t('connections.form.protocolSettings', {protocol: protocol.label})}
                  </Heading>
                  {hostnameField && (
                    <HStack gap={3} vAlign="start">
                      <StackItem size="fill">{parameterInput(hostnameField, '100%')}</StackItem>
                      {portField && parameterInput(portField, 112)}
                    </HStack>
                  )}
                  {usernameField && domainField && (
                    <Grid columns={2} gap={3}>
                      {parameterInput(usernameField, '100%')}
                      {parameterInput(domainField, '100%')}
                    </Grid>
                  )}
                  {afterRdpIdentityFields.map(field => parameterInput(field))}
                  {protocol.pluginId && protocol.setupActions && protocol.setupActions.length > 0 && (
                    <PluginSetupActions
                      pluginId={protocol.pluginId}
                      protocol={form.protocol}
                      connectionId={isNew ? undefined : form.id}
                      actions={protocol.setupActions}
                      parameters={form.fields}
                      onApplyParameters={params => setForm(f => applyPluginParameters(f, params))}
                      onApplyFieldOptions={options =>
                        setFieldOptionsState(prev => ({
                          protocol: form.protocol,
                          options: {
                            ...(prev.protocol === form.protocol ? prev.options : {}),
                            ...options,
                          },
                        }))
                      }
                    />
                  )}
                </VStack>

                {securityFields.length > 0 && (
                  <>
                    <Divider />
                    <VStack gap={4}>
                      <Heading level={3}>{t('connections.form.security')}</Heading>
                      {securityFields.map(field => parameterInput(field))}
                    </VStack>
                  </>
                )}
              </>
            )}

            {currentTab === 'display' && (
              <>
                {(displayFields.length > 0 || visualEffects.length > 0) && (
                  <>
                    <VStack gap={4}>
                      <Heading level={3}>{t('connections.form.display')}</Heading>
                      {displayFields.map(field => parameterInput(field))}
                      {visualEffects.length > 0 && (
                        <Collapsible
                          defaultIsOpen={visualEffectCount > 0}
                          trigger={
                            <HStack gap={2} vAlign="center">
                              <Heading level={4}>{t('connections.form.visualEffects')}</Heading>
                              {visualEffectCount > 0 && (
                                <Badge variant="neutral" label={String(visualEffectCount)} />
                              )}
                            </HStack>
                          }>
                          <VStack gap={4} paddingBlockStart={3}>
                            <Text color="secondary">{t('connections.protocols.trafficNote')}</Text>
                            {visualEffects.map(field => parameterInput(field))}
                          </VStack>
                        </Collapsible>
                      )}
                    </VStack>
                    <Divider />
                  </>
                )}

                <VStack gap={4}>
                  <Heading level={3}>{t('connections.form.clipboardAndInput')}</Heading>
                  {inputFields.map(field => parameterInput(field))}
                  {!isTerminal(form.protocol) && !isPlugin && (
                    <Switch
                      label={t('connections.form.desktopKeyBarLabel')}
                      description={t('connections.form.desktopKeyBarDescription')}
                      value={form.desktopKeyBar}
                      onChange={desktopKeyBar => update({desktopKeyBar})}
                    />
                  )}
                </VStack>
              </>
            )}

            {currentTab === 'features' && (
              <>
                {fileTransferSwitch(form.protocol) && (
                  <>
                    <FileTransferSettings
                      protocol={form.protocol}
                      fields={form.fields}
                      onChange={(name, value) => update({fields: {...form.fields, [name]: value}})}
                    />
                    <Divider />
                  </>
                )}

                {devicesFields.length > 0 && (
                  <>
                    <VStack gap={4}>
                      <Heading level={3}>{t('connections.form.devices')}</Heading>
                      {devicesFields.map(field => parameterInput(field))}
                    </VStack>
                    <Divider />
                  </>
                )}

                {canRecord && (
                  <RecordingSettings
                    recording={form.recording}
                    isOffInGateway={isRecordingOffInGateway}
                    onChange={recording => update({recording})}
                  />
                )}

                {form.protocol === 'rdp' && (
                  <>
                    <Divider />
                    <RdpClientSettings
                      rdpClient={form.rdpClient}
                      isRecorded={form.recording.record}
                      onChange={rdpClient => update({rdpClient})}
                    />
                  </>
                )}
              </>
            )}

            {currentTab === 'advanced' && (
              <>
                {!isPlugin && (
                  <>
                    <JumpHostSettings
                      fields={form.fields}
                      onChange={(name, value) => update({fields: {...form.fields, [name]: value}})}
                      storedSecret={storedSecret}
                    />

                    <Divider />
                  </>
                )}

                <AdvancedSettings
                  form={form}
                  onChange={update}
                  storedSecret={storedSecret}
                  isPlugin={isPlugin}
                  plugins={plugins}
                />
              </>
            )}
          </VStack>
        </VStack>
      </form>
    </FormDrawerLayout>
  );
}
